//! The order of the entries.

use std::borrow::Cow;
use std::cmp::Ordering;

use crate::entry::{Entry, LEVELS, Range};

/// How the texts are compared.
#[derive(Debug, Clone, Copy, Default)]
pub struct Rules {
    /// Blanks do not count, except between texts that are equal without them.
    pub letters: bool,
    pub german: bool,
    /// By the bytes of the text.
    pub bytes: bool,
}

/// What a text starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// There is no text.
    None,
    Symbol,
    /// Starts with a digit, but is no number.
    Mixed,
    Number(i32),
    Letter,
}

impl Group {
    pub fn of(text: &[u8]) -> Self {
        let Some(first) = text.first() else {
            return Self::None;
        };
        if first.is_ascii_punctuation() {
            return Self::Symbol;
        }
        if !first.is_ascii_digit() {
            return Self::Letter;
        }
        if !text.iter().all(u8::is_ascii_digit) {
            return Self::Mixed;
        }
        // Numeric keys use signed 32-bit group codes. Two overflowing
        // values coincide with the codes for mixed keys and letters.
        let value = text.iter().fold(0, |value: i32, digit| {
            value.wrapping_mul(10).wrapping_add(i32::from(digit - b'0'))
        });
        match value {
            -1 => Self::Mixed,
            -2 => Self::Letter,
            _ => Self::Number(value),
        }
    }

    fn rank(self, rules: Rules) -> u8 {
        match self {
            Self::None => 0,
            Self::Symbol => 1,
            Self::Mixed => 2,
            // Negative codes sort as text, even under German ordering.
            Self::Number(n) if n < 0 => 4,
            Self::Number(_) if rules.german => 5,
            Self::Number(_) => 3,
            Self::Letter => 4,
        }
    }
}

fn without_blank(text: &[u8]) -> &[u8] {
    match text {
        [b' ', rest @ ..] => rest,
        _ => text,
    }
}

/// The first different part decides. Large numbers overflow.
fn pages(a: &[i32], b: &[i32]) -> Ordering {
    let differences = a.iter().zip(b).map(|(a, b)| a.wrapping_sub(*b));
    let mut orders = differences.map(|difference| difference.cmp(&0));
    orders
        .find(|order| order.is_ne())
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

/// Replaces the letters that `german.sty` writes as `"a` or `"s`.
fn without_umlauts(text: &[u8]) -> Cow<'_, [u8]> {
    if !text.contains(&b'"') {
        return Cow::Borrowed(text);
    }
    let mut plain = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, next)) = rest.split_first() {
        rest = next;
        let second = match next.first() {
            Some(b'a' | b'o' | b'u' | b'A' | b'O' | b'U') => b'e',
            Some(b's') => b's',
            _ => 0,
        };
        if byte == b'"' && second != 0 {
            plain.extend_from_slice(&[next[0], second]);
            rest = &next[1..];
        } else {
            plain.push(byte);
        }
    }
    Cow::Owned(plain)
}

/// In German order, `"uber` acts like `ueber@"uber`. An explicit printed
/// text takes precedence and participates in the same comparison.
pub fn expand_umlauts(entry: &mut Entry) {
    for (key, actual) in entry.key.iter_mut().zip(&mut entry.actual) {
        if let Cow::Owned(plain) = without_umlauts(key)
            && *key != plain
        {
            let original = std::mem::replace(key, plain);
            if actual.is_empty() {
                *actual = original;
            }
        }
    }
}

impl Rules {
    pub fn compare(self, a: &Entry, b: &Entry) -> Ordering {
        if self.letters
            && !self.bytes
            && a.has_separator != b.has_separator
            && a.key[0] == b.key[0]
            && short_blank_key(&a.key[0])
        {
            return b.has_separator.cmp(&a.has_separator);
        }
        for level in 0..LEVELS {
            let order = self
                .texts(&a.key[level], &b.key[level])
                .then_with(|| self.texts(&a.actual[level], &b.actual[level]));
            if order.is_ne() {
                return order;
            }
        }
        pages(&a.page.parts, &b.page.parts).then_with(|| match (a.range, b.range) {
            (Range::None, Range::None) => a.encap.cmp(&b.encap),
            _ => (a.file, a.line).cmp(&(b.file, b.line)),
        })
    }

    fn texts(self, a: &[u8], b: &[u8]) -> Ordering {
        let groups = [a, b].map(Group::of);
        let ranks = groups.map(|group| group.rank(self));
        match groups {
            [Group::Number(a), Group::Number(b)] if a >= 0 && b >= 0 => a.cmp(&b),
            _ if ranks[0] != ranks[1] => ranks[0].cmp(&ranks[1]),
            [Group::Symbol | Group::Mixed, _] => a.cmp(b),
            _ if self.bytes => a.cmp(b),
            _ => self.folded(a, b).then_with(|| self.cases(a, b)),
        }
    }

    /// Without regard to capital letters.
    fn folded(self, a: &[u8], b: &[u8]) -> Ordering {
        let (mut a, mut b) = (a, b);
        while !a.is_empty() && !b.is_empty() {
            if self.letters {
                // Only one blank at a time.
                (a, b) = (without_blank(a), without_blank(b));
            }
            let next = |text: &[u8]| text.first().map(u8::to_ascii_lowercase);
            let order = next(a).cmp(&next(b));
            if order.is_ne() {
                return order;
            }
            (a, b) = (a.get(1..).unwrap_or(a), b.get(1..).unwrap_or(b));
        }
        a.len().min(1).cmp(&b.len().min(1))
    }

    /// For texts that are the same without regard to capital letters.
    fn cases(self, a: &[u8], b: &[u8]) -> Ordering {
        let Some((x, y)) = a.iter().zip(b).find(|(x, y)| x != y) else {
            return a.len().cmp(&b.len());
        };
        if !self.german {
            return x.cmp(y);
        }
        // Small letters first. With a blank on one side, `a b` and `ab`,
        // MakeIndex leaves the left text first in either direction.
        match x.is_ascii_uppercase() {
            true => Ordering::Greater,
            false => Ordering::Less,
        }
    }
}

/// In letter order, MakeIndex puts a short key with a following field
/// before the bare key if skipping one blank at a time leaves a final
/// blank. This occurs only at the top level and up to three bytes.
fn short_blank_key(text: &[u8]) -> bool {
    text.len() <= 3
        && Group::of(text) == Group::Letter
        && text.iter().rev().take_while(|&&byte| byte == b' ').count() % 2 == 1
}
