//! What the built-in functions do with text.
//!
//! A group that starts with `{\` outside of other braces is a "special character", such
//! as `{\'e}` or `{\ss}`. It counts as one character.

use std::ops::Range;

use crate::chars;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Open,
    Close,
    /// A `}` that nothing has opened.
    Stray,
    /// A character, and the number of braces around it.
    Char(u8, usize),
    /// The bytes of a special character with its braces, and the number of braces that
    /// are still open because the text ends.
    Special(Range<usize>, usize),
}

/// Splits a text into characters and braces.
pub struct Pieces<'a> {
    text: &'a [u8],
    pub at: usize,
    pub depth: usize,
}

impl<'a> Pieces<'a> {
    pub fn new(text: &'a [u8]) -> Self {
        Self {
            text,
            at: 0,
            depth: 0,
        }
    }

    fn special(&mut self) -> Piece {
        let start = self.at;
        let mut depth = 0;
        for &byte in &self.text[start..] {
            self.at += 1;
            match byte {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        Piece::Special(start..self.at, depth)
    }
}

impl Iterator for Pieces<'_> {
    type Item = Piece;

    fn next(&mut self) -> Option<Piece> {
        let byte = *self.text.get(self.at)?;
        if self.depth == 0 && self.text[self.at..].starts_with(b"{\\") {
            return Some(self.special());
        }
        self.at += 1;
        Some(match byte {
            b'{' => {
                self.depth += 1;
                Piece::Open
            }
            b'}' if self.depth == 0 => Piece::Stray,
            b'}' => {
                self.depth -= 1;
                Piece::Close
            }
            _ => Piece::Char(byte, self.depth),
        })
    }
}

/// How often BibTeX would complain that the braces do not match.
pub fn unbalanced(text: &[u8]) -> usize {
    let (mut depth, mut stray) = (0, 0);
    for &byte in text {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => stray += 1,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    stray + usize::from(depth > 0)
}

pub fn text_length(text: &[u8]) -> usize {
    let is_character = |piece: &Piece| matches!(piece, Piece::Char(..) | Piece::Special(..));
    Pieces::new(text).filter(is_character).count()
}

/// The first `count` characters, with the braces that are open at their end closed.
pub fn text_prefix(text: &[u8], count: i32) -> Vec<u8> {
    let mut left = count;
    let mut pieces = Pieces::new(text);
    let mut open = 0;
    while left > 0
        && let Some(piece) = pieces.next()
    {
        match piece {
            Piece::Char(..) => left -= 1,
            Piece::Special(_, unclosed) => {
                left -= 1;
                open = unclosed;
            }
            _ => {}
        }
    }
    let mut prefix = text[..pieces.at].to_vec();
    prefix.resize(prefix.len() + pieces.depth + open, b'}');
    prefix
}

/// `length` characters from `start`, which counts from the end if it is negative.
pub fn substring(text: &[u8], start: i32, length: i32) -> &[u8] {
    let size = text.len();
    let count = usize::try_from(length).unwrap_or(0);
    let distance = start.unsigned_abs() as usize;
    if count == 0 || distance == 0 || distance > size {
        return &[];
    }
    if start > 0 {
        let first = distance - 1;
        &text[first..size.min(first.saturating_add(count))]
    } else {
        let end = size + 1 - distance;
        &text[end.saturating_sub(count)..end]
    }
}

pub fn add_period(text: &[u8]) -> Vec<u8> {
    let mut result = text.to_vec();
    let last = text.iter().rev().find(|&&byte| byte != b'}');
    if !text.is_empty() && !last.is_some_and(|byte| b".?!".contains(byte)) {
        result.push(b'.');
    }
    result
}

/// The letters of the control sequences that stand for characters themselves.
fn foreign_letters(name: &[u8]) -> &[u8] {
    match name {
        b"i" | b"j" | b"o" | b"O" | b"l" | b"L" | b"oe" | b"OE" | b"ae" | b"AE" | b"ss" => name,
        b"aa" | b"AA" => &name[..1],
        _ => &[],
    }
}

/// The parts of a special character.
enum Inner<'a> {
    /// The name of a control sequence, without its backslash.
    Control(&'a [u8]),
    Byte(u8),
}

/// Splits what is between the braces of a special character.
fn inner_parts(mut text: &[u8]) -> impl Iterator<Item = Inner<'_>> {
    std::iter::from_fn(move || {
        let (&first, rest) = text.split_first()?;
        if first != b'\\' {
            text = rest;
            return Some(Inner::Byte(first));
        }
        let letters = rest
            .iter()
            .position(|&byte| !chars::is_letter(byte))
            .unwrap_or(rest.len());
        let (name, rest) = rest.split_at(letters);
        text = rest;
        Some(Inner::Control(name))
    })
}

/// Only letters, digits and spaces.
pub fn purify(text: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(text.len());
    let is_kept = |byte: u8| chars::is_letter(byte) || byte.is_ascii_digit();
    for piece in Pieces::new(text) {
        match piece {
            Piece::Char(byte, _) if is_kept(byte) => result.push(byte),
            Piece::Char(byte, _) if chars::is_white(byte) || chars::is_separator(byte) => {
                result.push(b' ');
            }
            Piece::Special(range, _) => {
                for part in inner_parts(&text[range]) {
                    match part {
                        Inner::Control(name) => result.extend_from_slice(foreign_letters(name)),
                        Inner::Byte(byte) if is_kept(byte) => result.push(byte),
                        Inner::Byte(_) => {}
                    }
                }
            }
            _ => {}
        }
    }
    result
}

/// The width in hundredths of a point, and how often the braces do not match.
pub fn width(text: &[u8]) -> (i32, usize) {
    let mut sum = 0i32;
    let mut add = |width: i32| sum = sum.wrapping_add(width);
    let mut depth = 0;
    let mut at = 0;
    let mut problems = 0;
    while let Some(&byte) = text.get(at) {
        if depth == 0 && text[at..].starts_with(b"{\\") {
            (at, depth) = special_width(text, at, &mut add);
            continue;
        }
        match byte {
            b'{' => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            b'}' => problems += 1,
            _ => {}
        }
        add(chars::width(byte));
        at += 1;
    }
    (sum, problems + usize::from(depth > 0))
}

/// Adds the characters of a special character. Returns where it ends and the number of
/// braces that are still open there. In contrast to the other functions, a brace after a
/// backslash does not count as a brace.
fn special_width(text: &[u8], start: usize, add: &mut impl FnMut(i32)) -> (usize, usize) {
    let mut depth = 1;
    let mut at = start + 1;
    while depth > 0
        && let Some(&byte) = text.get(at)
    {
        at += 1;
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'\\' => {
                let rest = &text[at..];
                let letters = rest.iter().take_while(|&&byte| chars::is_letter(byte));
                let length = letters.count();
                add(match &rest[..length] {
                    b"ss" => 500,
                    b"ae" => 722,
                    b"oe" => 778,
                    b"AE" => 903,
                    b"OE" => 1014,
                    name => foreign_letters(name)
                        .first()
                        .map_or(0, |&byte| chars::width(byte)),
                });
                at += length.max(usize::from(!rest.is_empty()));
                at += text[at..]
                    .iter()
                    .take_while(|&&byte| chars::is_white(byte))
                    .count();
            }
            _ => add(chars::width(byte)),
        }
    }
    (at, depth)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// All lower case, except for the first character and those after a colon.
    Title,
    Lower,
    Upper,
}

impl Case {
    fn change(self, byte: u8) -> u8 {
        match self {
            Case::Upper => byte.to_ascii_uppercase(),
            _ => byte.to_ascii_lowercase(),
        }
    }
}

/// Characters in braces stay, except in special characters.
///
/// For titles, `after_colon` tells whether a colon is in front, with or without white
/// space. BibTeX does not forget the one at the end of the title before.
pub fn change_case(text: &[u8], case: Case, after_colon: &mut bool) -> Vec<u8> {
    let mut result = Vec::with_capacity(text.len());
    // For titles: the next character keeps its case.
    let mut keep = true;
    let mut pieces = Pieces::new(text);
    loop {
        let start = pieces.at;
        let Some(piece) = pieces.next() else {
            return result;
        };
        let kept = keep && case == Case::Title;
        match piece {
            // BibTeX does not see a text such as `{\L` without an end.
            Piece::Special(range, _) if !kept && range.len() > 3 => {
                change_special(&text[range], case, &mut result);
            }
            Piece::Char(byte, 0) if !kept => result.push(case.change(byte)),
            _ => result.extend_from_slice(&text[start..pieces.at]),
        }
        let byte = text[start];
        if matches!(byte, b'{' | b'}') {
            keep = false;
            *after_colon = false;
        } else if case == Case::Title && pieces.depth == 0 {
            keep = *after_colon && chars::is_white(byte);
            *after_colon = byte == b':' || keep;
        }
    }
}

fn change_special(text: &[u8], case: Case, result: &mut Vec<u8>) {
    let mut parts = inner_parts(text).peekable();
    while let Some(part) = parts.next() {
        let name = match part {
            Inner::Byte(byte) => {
                result.push(case.change(byte));
                continue;
            }
            Inner::Control(name) => name,
        };
        match (case, name) {
            (Case::Upper, b"i" | b"j" | b"ss") => {
                // `\I`, `\J` and `\SS` do not exist everywhere.
                result.extend(name.to_ascii_uppercase());
                while parts
                    .next_if(|part| matches!(part, Inner::Byte(byte) if chars::is_white(*byte)))
                    .is_some()
                {}
            }
            _ => {
                result.push(b'\\');
                match foreign_letters(name) {
                    [] => result.extend_from_slice(name),
                    _ => result.extend(name.iter().map(|&byte| case.change(byte))),
                }
            }
        }
    }
}
