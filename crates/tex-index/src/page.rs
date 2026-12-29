//! Page numbers: `7`, `iv`, `B` or several of these with a compositor, `2-iv`.

/// Most parts of a page number.
const MAX_PARTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    RomanLower,
    RomanUpper,
    Arabic,
    AlphaLower,
    AlphaUpper,
}

use Kind::{AlphaLower, AlphaUpper, Arabic, RomanLower, RomanUpper};

const ROMAN_SIZE: i32 = 10_000;
const ALPHA_SIZE: i32 = 26;

/// The order of the kinds of numbers, as in the key `page_precedence`.
#[derive(Debug, Clone)]
pub struct Precedence {
    letters: Vec<u8>,
    /// Added to the numbers of each kind, in the order of [`Kind`]. The numbers of kinds
    /// can overlap, which matters for the order and for repeated pages only.
    offsets: [i32; 5],
}

impl Default for Precedence {
    fn default() -> Self {
        let roman = [0, ROMAN_SIZE];
        let arabic = 2 * ROMAN_SIZE;
        let alpha = arabic + ALPHA_SIZE;
        Self {
            letters: b"rnaRA".to_vec(),
            offsets: [roman[0], roman[1], arabic, alpha, alpha + ROMAN_SIZE],
        }
    }
}

impl Precedence {
    /// Sets a new order. An error leaves the
    /// usual offsets.
    pub fn set(&mut self, order: &[u8]) -> Result<(), Vec<u8>> {
        *self = Self::default();
        let most = self.letters.len();
        self.letters = order.to_vec();
        let mut offsets = self.offsets;
        let mut end = 0;
        for (at, &letter) in order.iter().enumerate() {
            if at == most {
                return Err(b"Page precedence specification string too long.\n".to_vec());
            }
            let (kind, size) = match letter {
                b'r' => (RomanLower, ROMAN_SIZE),
                b'R' => (RomanUpper, ROMAN_SIZE),
                b'n' => (Arabic, ROMAN_SIZE),
                b'a' => (AlphaLower, ALPHA_SIZE),
                b'A' => (AlphaUpper, ALPHA_SIZE),
                _ => {
                    let text = [
                        b"Unknow type `",
                        &[letter][..],
                        b"' in page precedence specification.\n",
                    ];
                    return Err(text.concat());
                }
            };
            if order[..at].contains(&letter) {
                let text = [
                    b"Multiple instances of type `",
                    &[letter][..],
                    b"' in page precedence specification `",
                    order,
                    b"'.\n",
                ];
                return Err(text.concat());
            }
            offsets[kind as usize] = end;
            end += size;
        }
        if !self.letters.contains(&b'n') {
            // Arabic numbers are always allowed and come last.
            offsets[Arabic as usize] = end + ROMAN_SIZE;
        }
        self.offsets = offsets;
        Ok(())
    }

    fn allows(&self, kind: Kind) -> bool {
        let letter = match kind {
            RomanLower => b'r',
            RomanUpper => b'R',
            Arabic => return true,
            AlphaLower => b'a',
            AlphaUpper => b'A',
        };
        self.letters.contains(&letter)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// As it was written.
    pub text: Vec<u8>,
    pub parts: Vec<i32>,
    pub kinds: Vec<Kind>,
}

impl Page {
    /// True if a range can go from this page to `end`: only their last parts can
    /// differ.
    pub fn is_in_range_with(&self, end: &Self) -> bool {
        let start = |page: &Self| page.parts.split_last().map(|(_, start)| start.to_vec());
        self.parts.len() == end.parts.len() && start(self) == start(end)
    }

    /// True if `next` is the page after this one: only the last part differs, by one.
    pub fn is_before(&self, next: &Self) -> bool {
        let (Some((last, start)), Some((next_last, next_start))) =
            (self.parts.split_last(), next.parts.split_last())
        else {
            return false;
        };
        // Only the first field determines the page type. The remaining fields
        // use their numeric values, including any overlap between kinds.
        self.kinds.first() == next.kinds.first()
            && start == next_start
            && last.wrapping_add(1) == *next_last
    }
}

/// Reads page numbers. A single letter can be a Roman number: that depends on the numbers
/// before it.
pub struct Reader<'a> {
    pub compositor: &'a [u8],
    pub precedence: &'a Precedence,
    /// The last kind of each part.
    last: [Option<Kind>; MAX_PARTS],
}

fn roman_value(letter: u8) -> Option<i32> {
    Some(match letter.to_ascii_lowercase() {
        b'i' => 1,
        b'v' => 5,
        b'x' => 10,
        b'l' => 50,
        b'c' => 100,
        b'd' => 500,
        b'm' => 1000,
        _ => return None,
    })
}

impl<'a> Reader<'a> {
    pub fn new(compositor: &'a [u8], precedence: &'a Precedence) -> Self {
        Self {
            compositor,
            precedence,
            last: [None; MAX_PARTS],
        }
    }

    /// The error is the text for the transcript.
    pub fn read(&mut self, text: &[u8]) -> Result<Page, Vec<u8>> {
        let mut page = Page {
            text: text.to_vec(),
            ..Page::default()
        };
        let mut rest = text;
        loop {
            let part = page.parts.len();
            if part == MAX_PARTS {
                let end = format!(" has too many fields (max. {MAX_PARTS}).");
                return Err([b"Page number ", rest, end.as_bytes()].concat());
            }
            let Some(kind) = self.kind(rest, part) else {
                self.last[part] = None;
                let text = [
                    b"Illegal page number ",
                    rest,
                    b" or page_precedence ",
                    &self.precedence.letters,
                    b".\n",
                ];
                return Err(text.concat());
            };
            // A malformed numeral still sets the kind used to disambiguate
            // the next one-letter page in this position.
            self.last[part] = Some(kind);
            let (value, length) = match kind {
                Arabic => self.number(rest)?,
                RomanLower | RomanUpper => self.roman(rest)?,
                AlphaLower => (i32::from(rest[0] - b'a'), 1),
                AlphaUpper => (i32::from(rest[0] - b'A'), 1),
            };
            let offset = self.precedence.offsets[kind as usize];
            page.parts.push(value.wrapping_add(offset));
            page.kinds.push(kind);
            match rest[length..].strip_prefix(self.compositor) {
                Some(next) => rest = next,
                // What follows a letter does not count.
                None => return Ok(page),
            }
        }
    }

    fn kind(&self, text: &[u8], part: usize) -> Option<Kind> {
        let first = *text.first()?;
        let (roman, alpha) = match first {
            b'0'..=b'9' => return Some(Arabic),
            b'a'..=b'z' => (RomanLower, AlphaLower),
            b'A'..=b'Z' => (RomanUpper, AlphaUpper),
            _ => return None,
        };
        let can_be = |kind| self.precedence.allows(kind).then_some(kind);
        if roman_value(first).is_none() {
            return can_be(alpha);
        }
        let is_same_case = |byte: &u8| byte.is_ascii_lowercase() == first.is_ascii_lowercase();
        let next = text.get(1).filter(|byte| is_same_case(byte));
        let is_roman = if next.is_some_and(|&byte| roman_value(byte).is_some()) {
            true
        } else {
            match self.last[part] {
                Some(kind) if kind == roman => true,
                Some(kind) if kind == alpha => false,
                _ => matches!(first.to_ascii_lowercase(), b'i' | b'v' | b'x'),
            }
        };
        match is_roman {
            true => can_be(roman).or(can_be(alpha)),
            false => can_be(alpha).or(can_be(roman)),
        }
    }

    /// The length of the text before the next compositor or the end.
    fn part_length(&self, text: &[u8]) -> usize {
        (0..text.len())
            .find(|&at| text[at..].starts_with(self.compositor))
            .unwrap_or(text.len())
    }

    fn number(&self, text: &[u8]) -> Result<(i32, usize), Vec<u8>> {
        let length = self.part_length(text);
        let mut value = 0i32;
        for (at, byte) in text[..length].iter().enumerate() {
            if !byte.is_ascii_digit() {
                return Err(illegal("Illegal Arabic digit", at, text));
            }
            value = value.wrapping_mul(10).wrapping_add(i32::from(byte - b'0'));
        }
        Ok((value, length))
    }

    fn roman(&self, text: &[u8]) -> Result<(i32, usize), Vec<u8>> {
        let length = self.part_length(text);
        let mut value = 0i32;
        let mut before = 0;
        for (at, byte) in text[..length].iter().enumerate() {
            let is_same_case = byte.is_ascii_lowercase() == text[0].is_ascii_lowercase();
            let Some(digit) = roman_value(*byte).filter(|_| is_same_case) else {
                return Err(illegal("Illegal Roman number", at, text));
            };
            value += digit;
            if before < digit {
                value -= 2 * before;
            }
            before = digit;
        }
        Ok((value, length))
    }
}

fn illegal(what: &str, at: usize, text: &[u8]) -> Vec<u8> {
    let start = format!("{what}: position {} in ", at + 1);
    [start.as_bytes(), text, b".\n"].concat()
}
