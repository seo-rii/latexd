//! Characters as bytes: UTF-8 in the input buffer and in strings, and the encodings
//! that input files may have in the profile with Unicode characters.
//!
//! The buffer and the strings may contain characters that Rust's `char` does not
//! know: a surrogate that a document writes as `^^^^d800` takes three bytes.

use crate::constants::*;

pub const REPLACEMENT: i32 = 0xFFFD;

/// Writes the UTF-8 form of `c` and returns its length.
#[inline]
pub fn encode(c: i32, bytes: &mut [u8; 4]) -> usize {
    let tail = |shift: i32| (c >> shift & 0x3F) as u8 | 0x80;
    match c {
        ..0x80 => {
            bytes[0] = c as u8;
            1
        }
        ..0x800 => {
            bytes[..2].copy_from_slice(&[(c >> 6) as u8 | 0xC0, tail(0)]);
            2
        }
        ..0x10000 => {
            bytes[..3].copy_from_slice(&[(c >> 12) as u8 | 0xE0, tail(6), tail(0)]);
            3
        }
        _ => {
            *bytes = [(c >> 18) as u8 | 0xF0, tail(12), tail(6), tail(0)];
            4
        }
    }
}

pub fn push(c: i32, text: &mut Vec<u8>) {
    let mut bytes = [0; 4];
    let length = encode(c, &mut bytes);
    text.extend_from_slice(&bytes[..length]);
}

/// The first character of a text that `encode` made, and its length.
#[inline]
pub fn decode(bytes: &[u8]) -> (i32, usize) {
    let bits = |k: usize| i32::from(bytes[k]) & 0x3F;
    match *bytes {
        [first @ 0xC0..0xE0, _, ..] => ((i32::from(first) & 0x1F) << 6 | bits(1), 2),
        [first @ 0xE0..0xF0, _, _, ..] => {
            ((i32::from(first) & 0xF) << 12 | bits(1) << 6 | bits(2), 3)
        }
        [first @ 0xF0..=0xFF, _, _, _, ..] => {
            let high = (i32::from(first) & 7) << 18 | bits(1) << 12;
            (high | bits(2) << 6 | bits(3), 4)
        }
        [first, ..] => (i32::from(first), 1),
        [] => (0, 1),
    }
}

/// The characters of a text that `encode` made.
pub fn characters(mut bytes: &[u8]) -> impl Iterator<Item = i32> + '_ {
    std::iter::from_fn(move || {
        if bytes.is_empty() {
            return None;
        }
        let (c, length) = decode(bytes);
        bytes = &bytes[length..];
        Some(c)
    })
}

/// The code units of a text that `encode` made.
pub fn utf16(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    characters(bytes).flat_map(|c| {
        let units = match c - 0x10000 {
            ..0 => [Some(c as u16), None],
            c => [0xD800 | (c >> 10) as u16, 0xDC00 | (c & 0x3FF) as u16].map(Some),
        };
        units.into_iter().flatten()
    })
}

/// How the bytes of an input file stand for characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputEncoding {
    /// The file tells it with a byte order mark; without one it is UTF-8.
    #[default]
    Auto,
    Utf8,
    /// Native byte order means the order of the usual machines.
    Utf16Le,
    Utf16Be,
    /// Every byte is the character with this number.
    Bytes,
    Ascii,
    /// The characters 128 to 255.
    Table(&'static str),
    #[cfg(feature = "encodings")]
    Other(&'static encoding_rs::Encoding),
}

/// A line whose bytes had to be changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConvertedLine {
    pub text: Vec<u8>,
    /// For every byte of `text`, where its character begins in the original.
    pub places: Vec<u32>,
    /// Number of invalid sequences that need a warning.
    pub invalid: usize,
}

impl ConvertedLine {
    fn push(&mut self, c: i32, place: usize) {
        push(c, &mut self.text);
        self.places.resize(self.text.len(), place as u32);
    }
}

const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
                     └┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";
const CP850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐\
                     └┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{AD}±‗¾¶§÷¸°¨·¹³²■\u{A0}";

impl InputEncoding {
    /// The encoding with a name that documents use; `None` if it is unknown.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase().replace('_', "-");
        Some(match name.as_str() {
            "auto" => Self::Auto,
            "utf8" => Self::Utf8,
            "utf16" | "utf16le" => Self::Utf16Le,
            "utf16be" => Self::Utf16Be,
            "bytes" | "latin1" | "l1" | "iso-8859-1" | "iso8859-1" => Self::Bytes,
            "ascii" | "us-ascii" => Self::Ascii,
            "cp437" | "ibm437" => Self::Table(CP437),
            "cp850" | "ibm850" => Self::Table(CP850),
            _ => return Self::other(&name),
        })
    }

    #[cfg(feature = "encodings")]
    fn other(name: &str) -> Option<Self> {
        let label = match name.strip_prefix("latin") {
            Some("9") => "l9".to_owned(),
            Some(number) => format!("l{number}"),
            None if name == "macroman" => "macintosh".to_owned(),
            None => name.to_owned(),
        };
        encoding_rs::Encoding::for_label_no_replacement(label.as_bytes()).map(Self::Other)
    }

    #[cfg(not(feature = "encodings"))]
    fn other(_name: &str) -> Option<Self> {
        None
    }

    /// The encoding of a file with these contents, and the length of its byte order mark.
    /// An explicit UTF-16 leaves the mark in the text.
    pub fn at_start(self, data: &[u8]) -> (Self, usize) {
        match (self, data) {
            (Self::Auto, [0xFE, 0xFF, ..]) => (Self::Utf16Be, 2),
            (Self::Auto, [0xFF, 0xFE, ..]) => (Self::Utf16Le, 2),
            (Self::Auto | Self::Utf8, [0xEF, 0xBB, 0xBF, ..]) => (Self::Utf8, 3),
            (Self::Auto, _) => (Self::Utf8, 0),
            _ => (self, 0),
        }
    }

    /// Length of the first line of `data` and of its end.
    pub fn line_length(self, data: &[u8]) -> (usize, usize) {
        let unit = |bytes: &[u8]| match *bytes {
            [a, b] if self == Self::Utf16Be => u16::from_be_bytes([a, b]),
            [a, b] => u16::from_le_bytes([a, b]),
            _ => 0,
        };
        if !matches!(self, Self::Utf16Be | Self::Utf16Le) {
            let length = data.iter().position(|&c| c == b'\n' || c == b'\r');
            let length = length.unwrap_or(data.len());
            let end = match data[length..] {
                [b'\r', b'\n', ..] => 2,
                [_, ..] => 1,
                [] => 0,
            };
            return (length, end);
        }
        let mut units = data.chunks(2).map(unit).enumerate();
        match units.find(|(_, unit)| [0xA, 0xD].contains(unit)) {
            None => (data.len(), 0),
            Some((at, end)) => {
                let double = end == 0xD && units.next().is_some_and(|(_, unit)| unit == 0xA);
                (2 * at, if double { 4 } else { 2 })
            }
        }
    }

    /// The text of a line in the form of the input buffer. `None` if its bytes have
    /// this form already.
    pub fn convert(self, line: &[u8]) -> Option<ConvertedLine> {
        let mut result = ConvertedLine::default();
        match self {
            Self::Auto | Self::Utf8 if std::str::from_utf8(line).is_ok() => return None,
            Self::Auto | Self::Utf8 => {
                let mut at = 0;
                while at < line.len() {
                    let (c, length) = read_utf8(&line[at..]);
                    result.push(c.unwrap_or(REPLACEMENT), at);
                    result.invalid += usize::from(c.is_none());
                    at += length;
                }
            }
            Self::Utf16Le | Self::Utf16Be => {
                let units = line.chunks(2).map(|unit| match *unit {
                    [a, b] if self == Self::Utf16Be => u16::from_be_bytes([a, b]),
                    [a, b] => u16::from_le_bytes([a, b]),
                    _ => REPLACEMENT as u16,
                });
                let mut at = 0;
                for c in char::decode_utf16(units) {
                    let c = c.map_or_else(|e| i32::from(e.unpaired_surrogate()), |c| c as i32);
                    result.push(c, at);
                    at += if c >= 0x10000 { 4 } else { 2 };
                }
            }
            _ if line.is_ascii() => return None,
            Self::Bytes | Self::Ascii | Self::Table(_) => {
                let table: Vec<i32> = match self {
                    Self::Table(text) => text.chars().map(|c| c as i32).collect(),
                    Self::Ascii => vec![REPLACEMENT; 128],
                    _ => (128..256).collect(),
                };
                for (at, &c) in line.iter().enumerate() {
                    let c = match c.checked_sub(128) {
                        Some(k) => table[usize::from(k)],
                        None => i32::from(c),
                    };
                    result.push(c, at);
                }
            }
            #[cfg(feature = "encodings")]
            Self::Other(encoding) => {
                let mut decoder = encoding.new_decoder_without_bom_handling();
                let mut start = 0;
                let mut text = String::with_capacity(16);
                for at in 0..=line.len() {
                    let last = at == line.len();
                    let byte = if last { &[][..] } else { &line[at..=at] };
                    text.clear();
                    let _ = decoder.decode_to_string(byte, &mut text, last);
                    for c in text.chars() {
                        result.push(c as i32, start);
                    }
                    if !text.is_empty() {
                        start = at + 1;
                    }
                }
            }
        }
        Some(result)
    }
}

/// Reads a character as XeTeX does. A stray continuation byte is a character of its
/// own, and the form of a character may be longer than necessary; anything else that is
/// wrong is `None`.
fn read_utf8(bytes: &[u8]) -> (Option<i32>, usize) {
    let (first, length) = match bytes[0] {
        c @ 0xC0..0xE0 => (i32::from(c) & 0x1F, 2),
        c @ 0xE0..0xF0 => (i32::from(c) & 0xF, 3),
        c @ 0xF0..0xF8 => (i32::from(c) & 7, 4),
        0xF8.. => return (None, 1),
        c => return (Some(i32::from(c)), 1),
    };
    let mut c = first;
    for k in 1..length {
        match bytes.get(k) {
            Some(next @ 0x80..0xC0) => c = c << 6 | i32::from(next & 0x3F),
            _ => return (None, k),
        }
    }
    (Some(c).filter(|&c| c <= MAX_CHAR), length)
}

/// `\XeTeXinputnormalization`: the composed (1) or decomposed (2) form of a line. `None`
/// if the line has it already. Characters that are not text stay as they are.
#[cfg(feature = "encodings")]
pub fn normalized(line: &[u8], form: i32) -> Option<ConvertedLine> {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

    if !matches!(form, 1 | 2) || line.is_ascii() {
        return None;
    }
    let text = std::str::from_utf8(line).ok()?;
    let change = |text: &str| -> String {
        if form == 1 {
            text.nfc().collect()
        } else {
            text.nfd().collect()
        }
    };
    let whole = change(text);
    if whole == text {
        return None;
    }
    // The places of the characters of a cluster are the place of its first one.
    let mut result = ConvertedLine::default();
    let mut start = 0;
    let joins = |c: char| is_combining_mark(c) || ('\u{1160}'..'\u{1200}').contains(&c);
    let starts = text.char_indices().filter(|(_, c)| !joins(*c)).skip(1);
    for end in starts.map(|(at, _)| at).chain([text.len()]) {
        for c in change(&text[start..end]).chars() {
            result.push(c as i32, start);
        }
        start = end;
    }
    result.places.resize(whole.len(), start as u32);
    result.text = whole.into_bytes();
    Some(result)
}

#[cfg(not(feature = "encodings"))]
pub fn normalized(_line: &[u8], _form: i32) -> Option<ConvertedLine> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(encoding: &str, line: &[u8]) -> (String, usize) {
        let line = InputEncoding::named(encoding)
            .and_then(|encoding| encoding.convert(line))
            .unwrap();
        assert_eq!(line.text.len(), line.places.len());
        (String::from_utf8(line.text).unwrap(), line.invalid)
    }

    #[test]
    fn characters_survive_the_way_through_bytes() {
        let all = [
            0, 0x7F, 0x80, 0x7FF, 0x800, 0xD800, 0xFFFF, 0x10000, MAX_CHAR,
        ];
        let mut text = Vec::new();
        all.iter().for_each(|&c| push(c, &mut text));
        assert_eq!(characters(&text).collect::<Vec<_>>(), all);
        assert_eq!(decode(b"\xC3"), (0xC3, 1));
    }

    #[test]
    fn invalid_utf8_is_read_as_xetex_does() {
        assert_eq!(InputEncoding::Utf8.convert("é".as_bytes()), None);
        let line = b"a\xffb\x80c\xc3(d\xe4\xb8 e\xf0\x9f\x98h\xf4\x90\x80\x80i\xf8\x88k\xe2\x82";
        let expected =
            "a\u{FFFD}b\u{80}c\u{FFFD}(d\u{FFFD} e\u{FFFD}h\u{FFFD}i\u{FFFD}\u{88}k\u{FFFD}";
        assert_eq!(converted("utf8", line), (expected.to_owned(), 7));
        // Forms that are too long, and surrogates, are accepted.
        assert_eq!(converted("utf8", b"\xe0\x81\x81").0, "A");
        let line = InputEncoding::Utf8.convert(b"\xed\xa0\x80").unwrap();
        assert_eq!((line.text, line.invalid), (b"\xed\xa0\x80".to_vec(), 0));
    }

    #[test]
    fn eight_bit_encodings_become_unicode() {
        assert_eq!(InputEncoding::named("latin1").unwrap().convert(b"a"), None);
        assert_eq!(converted("bytes", b"\xe9\x80").0, "é\u{80}");
        assert_eq!(converted("ascii", b"a\xe9").0, "a\u{FFFD}");
        assert_eq!(converted("cp437", b"\x80\xff").0, "Ç\u{A0}");
        assert_eq!(converted("cp850", b"\x9b\xd5").0, "øı");
        for table in [CP437, CP850] {
            assert_eq!(table.chars().count(), 128);
        }
        assert_eq!(InputEncoding::named("xyz"), None);
    }

    #[cfg(feature = "encodings")]
    #[test]
    fn other_encodings_become_unicode() {
        assert_eq!(converted("cp1251", b"\xe9 \xa1").0, "й Ў");
        assert_eq!(converted("latin2", b"\xa1").0, "Ą");
        assert_eq!(converted("latin9", b"\xa4").0, "€");
        assert_eq!(converted("macroman", b"\xe9\x80").0, "ÈÄ");
        assert_eq!(converted("KOI8-R", b"\xe9").0, "И");
        let line = InputEncoding::named("euc-kr").unwrap();
        let line = line.convert(b"x\xb0\xa1y").unwrap();
        assert_eq!(line.text, "x가y".as_bytes());
        assert_eq!(line.places, [0, 1, 1, 1, 3]);
    }

    #[test]
    fn lines_end_in_all_encodings() {
        let utf8 = InputEncoding::Utf8;
        assert_eq!(utf8.line_length(b"ab\r\nc"), (2, 2));
        assert_eq!(utf8.line_length(b"ab\rc"), (2, 1));
        assert_eq!(utf8.line_length(b"ab"), (2, 0));
        let (encoding, mark) = InputEncoding::Auto.at_start(b"\xfe\xff\0a");
        assert_eq!((encoding, mark), (InputEncoding::Utf16Be, 2));
        assert_eq!(encoding.line_length(b"\0a\x0a\0\0\x0a\0b"), (4, 2));
        assert_eq!(encoding.line_length(b"\0\x0d\0\x0a"), (0, 4));
        let line = encoding.convert(b"\xd8\x3d\xde\0\0a").unwrap();
        assert_eq!(line.text, "\u{1F600}a".as_bytes());
        assert_eq!(line.places, [0, 0, 0, 0, 4]);
        assert_eq!(InputEncoding::Bytes.at_start(b"\xfe\xff").1, 0);
        assert_eq!(InputEncoding::Auto.at_start(b"\xef\xbb\xbfa"), (utf8, 3));
    }

    #[cfg(feature = "encodings")]
    #[test]
    fn lines_are_normalized() {
        let line = normalized("xe\u{301} \u{1112}\u{1161}\u{11ab}y".as_bytes(), 1).unwrap();
        assert_eq!(line.text, "xé 한y".as_bytes());
        assert_eq!(line.places, [0, 1, 1, 4, 5, 5, 5, 14]);
        let line = normalized("é한".as_bytes(), 2).unwrap();
        assert_eq!(line.text, "e\u{301}\u{1112}\u{1161}\u{11ab}".as_bytes());
        assert_eq!(line.places[..4], [0, 0, 0, 2]);
        assert_eq!(normalized("é".as_bytes(), 1), None);
        assert_eq!(normalized("é".as_bytes(), 3), None);
    }
}
