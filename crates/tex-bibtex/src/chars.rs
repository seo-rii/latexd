//! How BibTeX classifies bytes. Bytes above 127 are ordinary characters.

/// A carriage return is white space, so files with DOS line ends work.
pub fn is_white(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r')
}

/// These separate the words of a name, like white space.
pub fn is_separator(byte: u8) -> bool {
    matches!(byte, b'-' | b'~')
}

pub fn is_letter(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte >= 0x80
}

/// Characters that names of functions, fields, macros and entry types may contain.
pub fn is_name(byte: u8) -> bool {
    let forbidden = matches!(
        byte,
        b'"' | b'#' | b'%' | b'\'' | b'(' | b')' | b',' | b'=' | b'{' | b'}'
    );
    !forbidden && byte > b' '
}

/// The text without white space at its ends.
pub fn trim(mut text: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = text
        && is_white(*first)
    {
        text = rest;
    }
    trim_end(text)
}

pub fn trim_end(mut text: &[u8]) -> &[u8] {
    while let [rest @ .., last] = text
        && is_white(*last)
    {
        text = rest;
    }
    text
}

/// Width in hundredths of a point, in the font cmr10 at its design size.
pub fn width(byte: u8) -> i32 {
    match byte {
        b' '..=b'~' => i32::from(WIDTHS[usize::from(byte - b' ')]),
        _ => 0,
    }
}

#[rustfmt::skip]
const WIDTHS: [u16; 95] = [
    278, 278, 500, 833, 500, 833, 778, 278, 389, 389, 500, 778, 278, 333, 278, 500,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 278, 778, 472, 472,
    778, 750, 708, 722, 764, 681, 653, 785, 750, 361, 514, 778, 625, 917, 750, 778,
    681, 778, 736, 556, 722, 750, 750, 1028, 750, 750, 611, 278, 500, 278, 500, 278,
    278, 500, 556, 444, 556, 444, 306, 500, 556, 278, 306, 528, 278, 833, 556, 500,
    556, 528, 392, 394, 389, 556, 528, 722, 528, 528, 444, 500, 1000, 500, 500,
];
