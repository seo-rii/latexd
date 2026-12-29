//! PDF objects as they are written in a `\special`.

use std::sync::Arc;

use crate::pdf::page::Bytes;

/// A PDF object. Numbers, strings and names keep their text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A number, `true`, `false` or `null`.
    Word(Bytes),
    /// With its delimiters.
    String(Bytes),
    /// Without the slash.
    Name(Bytes),
    Array(Vec<Value>),
    Dict(Dict),
    /// `@name`
    Named(Bytes),
    /// `12 0 R`
    Object(i32),
}

/// The entries in the order in which they came.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dict(pub Vec<(Bytes, Value)>);

impl Dict {
    pub fn get(&self, key: &str) -> Option<&Value> {
        let mut entries = self.0.iter();
        entries.find_map(|(name, value)| (**name == *key.as_bytes()).then_some(value))
    }

    pub fn set(&mut self, key: &[u8], value: Value) {
        match self.0.iter_mut().find(|(name, _)| **name == *key) {
            Some((_, old)) => *old = value,
            None => self.0.push((key.into(), value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let at = self
            .0
            .iter()
            .position(|(name, _)| **name == *key.as_bytes())?;
        Some(self.0.remove(at).1)
    }

    /// Takes the entries of `other`. With `deep`, dictionaries in both are joined.
    pub fn merge(&mut self, other: Self, deep: bool) {
        for (key, value) in other.0 {
            let old = self.0.iter_mut().find(|(name, _)| *name == key);
            match (old, value) {
                (Some((_, Value::Dict(old))), Value::Dict(new)) if deep => old.merge(new, false),
                (Some((_, old)), value) => *old = value,
                (None, value) => self.0.push((key, value)),
            }
        }
    }

    /// The entries without `<<` and `>>`.
    pub fn entries(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (key, value) in &self.0 {
            if !out.is_empty() {
                out.push(b' ');
            }
            out.push(b'/');
            out.extend_from_slice(key);
            out.push(b' ');
            value.write(&mut out);
        }
        out
    }

    /// Reads entries that stand without `<<` and `>>`.
    pub fn from_entries(data: &[u8]) -> Self {
        let mut reader = Reader::new(data);
        reader.entries(0)
    }
}

impl Value {
    pub fn word(text: impl AsRef<[u8]>) -> Self {
        Self::Word(text.as_ref().into())
    }

    pub fn name(text: &str) -> Self {
        Self::Name(text.as_bytes().into())
    }

    /// A string with these bytes.
    pub fn string(bytes: &[u8]) -> Self {
        Self::String([&b"("[..], &escaped(bytes), b")"].concat().into())
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Word(text) | Self::String(text) => out.extend_from_slice(text),
            Self::Name(name) => {
                out.push(b'/');
                out.extend_from_slice(name);
            }
            Self::Array(items) => {
                out.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(b' ');
                    }
                    item.write(out);
                }
                out.push(b']');
            }
            Self::Dict(dict) => {
                out.extend_from_slice(b"<< ");
                out.extend_from_slice(&dict.entries());
                out.extend_from_slice(b" >>");
            }
            Self::Named(_) => out.extend_from_slice(b"null"),
            Self::Object(number) => out.extend_from_slice(format!("{number} 0 R").as_bytes()),
        }
    }

    pub fn bytes(&self) -> Bytes {
        let mut out = Vec::new();
        self.write(&mut out);
        out.into()
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Word(text) => std::str::from_utf8(text).ok()?.parse().ok(),
            _ => None,
        }
    }

    pub fn is_name(&self, text: &str) -> bool {
        matches!(self, Self::Name(name) if **name == *text.as_bytes())
    }

    /// The characters of a string.
    pub fn decoded(&self) -> Option<Vec<u8>> {
        match self {
            Self::String(text) => Some(decoded(text)),
            _ => None,
        }
    }

    /// Calls `f` for each value inside, innermost first.
    pub fn visit(&mut self, f: &mut impl FnMut(&mut Self)) {
        match self {
            Self::Array(items) => items.iter_mut().for_each(|item| item.visit(f)),
            Self::Dict(dict) => dict.0.iter_mut().for_each(|(_, value)| value.visit(f)),
            _ => {}
        }
        f(self);
    }
}

/// The bytes of a string between parentheses. Everything that needs no escape
/// stays, so equal strings give equal text.
pub fn escaped(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', byte]),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(byte),
        }
    }
    out
}

/// The bytes that a string with delimiters stands for.
fn decoded(text: &[u8]) -> Vec<u8> {
    let inner = text
        .get(1..text.len().saturating_sub(1))
        .unwrap_or_default();
    let mut out = Vec::new();
    if text.first() == Some(&b'<') {
        let digits: Vec<u8> = inner
            .iter()
            .filter_map(|&byte| char::from(byte).to_digit(16))
            .map(|digit| digit as u8)
            .collect();
        for pair in digits.chunks(2) {
            out.push(pair[0] << 4 | pair.get(1).copied().unwrap_or(0));
        }
        return out;
    }
    let mut at = 0;
    while let Some(&byte) = inner.get(at) {
        at += 1;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let Some(&next) = inner.get(at) else { break };
        at += 1;
        match next {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'\n' => {}
            b'0'..=b'7' => {
                let mut value = u32::from(next - b'0');
                for _ in 0..2 {
                    match inner.get(at) {
                        Some(&digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            at += 1;
                        }
                        _ => break,
                    }
                }
                out.push(value as u8);
            }
            other => out.push(other),
        }
    }
    out
}

/// Deeper objects are not read.
const MAX_DEPTH: usize = 100;

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0C | 0)
}

fn ends_word(byte: u8) -> bool {
    is_blank(byte) || b"()<>[]{}/%@".contains(&byte)
}

/// Reads the text of a `\special`.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// What has not been read.
    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.at..]
    }

    pub fn skip_blanks(&mut self) {
        while self.rest().first().is_some_and(|&byte| is_blank(byte)) {
            self.at += 1;
        }
    }

    pub fn is_empty(&mut self) -> bool {
        self.skip_blanks();
        self.rest().is_empty()
    }

    /// The next character that is not blank.
    pub fn peek(&mut self) -> Option<u8> {
        self.skip_blanks();
        self.rest().first().copied()
    }

    /// Reads `text` if it comes next.
    pub fn accept(&mut self, text: &str) -> bool {
        self.skip_blanks();
        let found = self.rest().starts_with(text.as_bytes());
        if found {
            self.at += text.len();
        }
        found
    }

    /// Letters, digits and underscores that begin with a letter.
    pub fn identifier(&mut self) -> Option<&'a str> {
        let first = self.peek()?;
        if !first.is_ascii_alphabetic() {
            return None;
        }
        let rest = self.rest();
        let length = rest
            .iter()
            .take_while(|&&byte| byte.is_ascii_alphanumeric() || byte == b'_')
            .count();
        self.at += length;
        std::str::from_utf8(&rest[..length]).ok()
    }

    /// Everything up to the next blank or delimiter.
    pub fn token(&mut self) -> &'a [u8] {
        self.skip_blanks();
        let rest = self.rest();
        let length = rest.iter().take_while(|&&byte| !ends_word(byte)).count();
        self.at += length;
        &rest[..length]
    }

    pub fn number(&mut self) -> Option<f64> {
        self.skip_blanks();
        let rest = self.rest();
        let sign = usize::from(matches!(rest.first(), Some(b'+' | b'-')));
        let mut dot = false;
        let length = rest[sign..]
            .iter()
            .take_while(|&&byte| {
                byte.is_ascii_digit() || byte == b'.' && !std::mem::replace(&mut dot, true)
            })
            .count();
        let text = std::str::from_utf8(&rest[..sign + length]).ok()?;
        if !text.bytes().any(|byte| byte.is_ascii_digit()) {
            return None;
        }
        self.at += sign + length;
        text.parse().ok()
    }

    pub fn numbers<const N: usize>(&mut self) -> Option<[f64; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = self.number()?;
        }
        Some(values)
    }

    /// A length in PDF units. The unit may be missing at the end only.
    pub fn length(&mut self) -> Option<f64> {
        let value = self.number()?;
        self.skip_blanks();
        if self.rest().starts_with(b"true") {
            self.at += 4;
            self.skip_blanks();
        }
        let unit = self.rest();
        let length = unit
            .iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count();
        let size = match &unit[..length] {
            b"" => 1.0,
            b"pt" => 72.0 / 72.27,
            b"bp" => 1.0,
            b"in" => 72.0,
            b"cm" => 72.0 / 2.54,
            b"mm" => 72.0 / 25.4,
            b"pc" => 12.0 * 72.0 / 72.27,
            b"dd" => 1238.0 / 1157.0 * 72.0 / 72.27,
            b"cc" => 12.0 * 1238.0 / 1157.0 * 72.0 / 72.27,
            b"sp" => 72.0 / 72.27 / 65536.0,
            _ => return None,
        };
        self.at += length;
        Some(value * size)
    }

    /// `@name`
    pub fn object_name(&mut self) -> Option<Bytes> {
        self.skip_blanks();
        let name = self.rest().strip_prefix(b"@")?;
        let length = name.iter().take_while(|&&byte| !ends_word(byte)).count();
        if length == 0 {
            return None;
        }
        self.at += 1 + length;
        Some(name[..length].into())
    }

    /// A string with its delimiters.
    fn string(&mut self) -> Option<Bytes> {
        self.skip_blanks();
        let rest = self.rest();
        let length = match rest.first()? {
            b'(' => {
                let (mut level, mut at) = (0, 0);
                loop {
                    match rest.get(at)? {
                        b'\\' => at += 1,
                        b'(' => level += 1,
                        b')' => level -= 1,
                        _ => {}
                    }
                    at += 1;
                    if level == 0 {
                        break at;
                    }
                }
            }
            b'<' => rest.iter().position(|&byte| byte == b'>')? + 1,
            _ => return None,
        };
        self.at += length;
        rest.get(..length).map(Into::into)
    }

    pub fn value(&mut self) -> Option<Value> {
        self.value_in(0)
    }

    pub fn dict(&mut self) -> Option<Dict> {
        match self.value()? {
            Value::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    fn value_in(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let first = self.peek()?;
        Some(match first {
            b'<' if self.rest().starts_with(b"<<") => {
                self.at += 2;
                let entries = self.entries(depth + 1);
                if !self.accept(">>") {
                    return None;
                }
                Value::Dict(entries)
            }
            b'(' | b'<' => Value::String(self.string()?),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                while !self.accept("]") {
                    items.push(self.value_in(depth + 1)?);
                }
                Value::Array(items)
            }
            b'/' => {
                self.at += 1;
                let rest = self.rest();
                let length = rest
                    .iter()
                    .take_while(|&&byte| byte == b'@' || !ends_word(byte))
                    .count();
                self.at += length;
                Value::Name(rest[..length].into())
            }
            b'@' => Value::Named(self.object_name()?),
            _ => {
                let word = self.token();
                if word.is_empty() {
                    return None;
                }
                self.reference(word)
                    .unwrap_or_else(|| Value::Word(Arc::from(word)))
            }
        })
    }

    /// The rest of `12 0 R` after its first number.
    fn reference(&mut self, word: &[u8]) -> Option<Value> {
        let number = std::str::from_utf8(word).ok()?.parse::<u32>().ok()?;
        let mut ahead = *self;
        if ahead.token() != b"0" || ahead.token() != b"R" {
            return None;
        }
        self.at = ahead.at;
        i32::try_from(number).ok().map(Value::Object)
    }

    fn entries(&mut self, depth: usize) -> Dict {
        let mut dict = Dict::default();
        while self.peek() == Some(b'/') {
            let Some(Value::Name(key)) = self.value_in(depth) else {
                break;
            };
            let Some(value) = self.value_in(depth) else {
                break;
            };
            dict.set(&key, value);
        }
        dict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &Value) -> String {
        String::from_utf8(value.bytes().to_vec()).unwrap()
    }

    #[test]
    fn objects_are_read_and_written() {
        let source = b"<</A[1 -2.5 true/B(a\\)(b))]/C<</D 12 0 R/E<4142>>>/F @x/G null>> rest";
        let mut reader = Reader::new(source);
        let value = reader.value().unwrap();
        assert_eq!(
            text(&value),
            "<< /A [1 -2.5 true /B (a\\)(b))] /C << /D 12 0 R /E <4142> >> /F null /G null >>"
        );
        assert_eq!(reader.rest(), b" rest");
        for broken in ["<</A 1", "[1 2", "(a", "<41", "", ">>", "]"] {
            assert_eq!(Reader::new(broken.as_bytes()).value(), None, "{broken}");
        }
        let deep = "[".repeat(5000);
        assert_eq!(Reader::new(deep.as_bytes()).value(), None);
    }

    #[test]
    fn strings_are_decoded() {
        let decode = |text: &str| {
            Reader::new(text.as_bytes())
                .value()
                .unwrap()
                .decoded()
                .unwrap()
        };
        assert_eq!(decode("(a\\(b\\)\\\\\\101\\n)"), b"a(b)\\A\n");
        assert_eq!(decode("<41 4>"), b"A@");
        assert_eq!(text(&Value::string(b"a(b)\\\r")), "(a\\(b\\)\\\\\\r)");
    }

    #[test]
    fn dictionaries_are_merged() {
        let read = |text: &str| Dict::from_entries(text.as_bytes());
        let mut dict = read("/A 1 /B << /C 1 >>");
        dict.merge(read("/A 2 /B << /D 2 >>"), true);
        assert_eq!(dict.entries(), b"/A 2 /B << /C 1 /D 2 >>");
        dict.merge(read("/B << /E 3 >> /F 4"), false);
        assert_eq!(dict.entries(), b"/A 2 /B << /E 3 >> /F 4");
    }

    #[test]
    fn numbers_and_lengths() {
        let mut reader = Reader::new(b"-1.5 +.5 7.");
        assert_eq!(reader.numbers(), Some([-1.5, 0.5, 7.0]));
        let length = |text: &str| Reader::new(text.as_bytes()).length();
        assert_eq!(length("1 true in"), Some(72.0));
        assert_eq!(length("3bp"), Some(3.0));
        assert_eq!(length("2 height"), None);
        assert_eq!(length("x"), None);
        assert!((length("72.27pt").unwrap() - 72.0).abs() < 1e-9);
    }
}
