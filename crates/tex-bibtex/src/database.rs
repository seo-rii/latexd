//! Reads `.bib` files.

use std::collections::HashMap;
use std::ops::Range;

use crate::entries::{Collector, Found};
use crate::heap::{Heap, Text};
use crate::report::{Report, Stop};
use crate::source::Source;
use crate::{Limits, chars};

/// What the style has to say about names in a database.
pub trait Names {
    /// The index of a field.
    fn field(&self, name: &[u8]) -> Option<usize>;
    /// The function for a type of entries.
    fn kind(&self, name: &[u8]) -> Option<usize>;
}

pub struct Reader<'a> {
    pub names: &'a dyn Names,
    pub strings: &'a mut HashMap<Vec<u8>, Text>,
    pub preamble: &'a mut Vec<u8>,
    pub collector: &'a mut Collector,
    pub heap: &'a Heap,
    pub report: &'a mut Report,
    pub limits: Limits,
    pub steps: &'a mut u64,
}

enum Wrong {
    /// An error in the current entry or command.
    Text(Vec<u8>),
    Stop(Stop),
}

fn wrong<T>(text: impl AsRef<[u8]>) -> Result<T, Wrong> {
    Err(Wrong::Text(text.as_ref().to_vec()))
}

/// How to treat names of strings that are not defined.
#[derive(Clone, Copy)]
enum Use<'a> {
    /// The value is not needed.
    Skip,
    Store,
    /// The value of this string.
    Define(&'a [u8]),
}

impl Reader<'_> {
    pub fn read(&mut self, source: &mut Source) -> Result<(), Stop> {
        while source.next_line() {
            // Text outside of entries is a comment.
            while source.take_until(|byte| byte == b'@').end < source.line.len() {
                source.at += 1;
                self.item(source)?;
                // BibTeX looks for the end of the file here, so it ignores what follows
                // an entry in the last line.
                if source.is_last_line() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn item(&mut self, source: &mut Source) -> Result<(), Stop> {
        let mut rest = "entry";
        match self.item_or_error(source, &mut rest) {
            Ok(()) => {}
            Err(Wrong::Stop(stop)) => return Err(stop),
            Err(Wrong::Text(text)) => {
                self.report.error(&text, source.place());
                self.report.context(source);
                let text = format!("I'm skipping whatever remains of this {rest}");
                self.report.line(text.as_bytes());
            }
        }
        self.report.check_size()?;
        self.check_memory(self.collector.size(0))
    }

    fn check_memory(&self, more: usize) -> Result<(), Stop> {
        let size = self.heap.live() + self.preamble.len();
        match size.saturating_add(more) > self.limits.memory {
            true => Err(Stop::Memory(self.limits.memory)),
            false => Ok(()),
        }
    }

    /// Strings can contain strings, so a short file can have very long values.
    fn append(&mut self, value: &mut Value, text: &Text) -> Result<(), Wrong> {
        value.append(text);
        *self.steps += text.len() as u64 / 16;
        if *self.steps > self.limits.steps {
            return Err(Wrong::Stop(Stop::Steps(self.limits.steps)));
        }
        self.check_memory(value.0.len()).map_err(Wrong::Stop)
    }

    /// Sets `rest` to what the reader is in.
    fn item_or_error(&mut self, source: &mut Source, rest: &mut &'static str) -> Result<(), Wrong> {
        skip_white(source)?;
        let kind = take_name(source, "an entry type", b"{(")?;
        let kind = source.lower(kind);
        match &kind[..] {
            b"comment" => Ok(()),
            b"preamble" => {
                *rest = "command";
                let close = open(source)?;
                let value = self.value(source, close, Use::Store)?;
                self.preamble.extend_from_slice(&value);
                expect_close(source, close, "preamble")
            }
            b"string" => {
                *rest = "command";
                self.string(source)
            }
            _ => self.entry(source, &kind),
        }
    }

    fn string(&mut self, source: &mut Source) -> Result<(), Wrong> {
        let close = open(source)?;
        skip_white(source)?;
        let name = take_name(source, "a string name", b"=")?;
        let name = source.lower(name);
        // This stays if there is an error in the value.
        self.strings.insert(name.clone(), self.heap.text(&name[..]));
        expect_equals(source)?;
        let value = self.value(source, close, Use::Define(&name))?;
        self.strings.insert(name, self.heap.text(value));
        expect_close(source, close, "string")
    }

    fn entry(&mut self, source: &mut Source, kind: &[u8]) -> Result<(), Wrong> {
        let close = open(source)?;
        skip_white(source)?;
        let key = source.take_until(|byte| {
            byte == b',' || chars::is_white(byte) || (close == b'}' && byte == b'}')
        });
        let key = source.line[key].to_vec();
        let index = match self.collector.find(&key, self.heap) {
            Found::New(index) => Some(index),
            Found::Unwanted => None,
            Found::Repeated => return wrong("Repeated entry"),
        };
        if let Some(index) = index {
            let function = self.names.kind(kind);
            self.collector.set_kind(index, function);
            if function.is_none() {
                let text = [
                    b"entry type for \"",
                    &key[..],
                    b"\" isn't style-file defined\n",
                ];
                self.report.warning(&text.concat(), source.place());
            }
        }
        loop {
            skip_white(source)?;
            if source.peek() == Some(close) {
                source.at += 1;
                return Ok(());
            }
            if source.peek() != Some(b',') {
                let close = char::from(close);
                return wrong(format!("I was expecting a `,' or a `{close}'"));
            }
            source.at += 1;
            skip_white(source)?;
            if source.peek() != Some(close) {
                self.field(source, close, index)?;
            }
        }
    }

    fn field(&mut self, source: &mut Source, close: u8, entry: Option<usize>) -> Result<(), Wrong> {
        let name = take_name(source, "a field name", b"=")?;
        let name = entry.map(|_| source.lower(name)).unwrap_or_default();
        expect_equals(source)?;
        let field = entry.and_then(|entry| Some((entry, self.names.field(&name)?)));
        let Some((entry, field)) = field else {
            return self.value(source, close, Use::Skip).map(|_| ());
        };
        let value = self.value(source, close, Use::Store)?;
        if self.collector.has_field(entry, field) {
            let key = self.collector.key(entry);
            let text = [
                b"I'm ignoring ",
                &key[..],
                b"'s extra \"",
                &name,
                b"\" field\n",
            ];
            self.report.warning(&text.concat(), source.place());
        } else {
            let value = self.heap.text_from_file(chars::trim(&value));
            self.collector.set_field(entry, field, value);
        }
        Ok(())
    }

    /// Reads `part # part ...` and stops at what follows it.
    fn value(&mut self, source: &mut Source, close: u8, usage: Use<'_>) -> Result<Vec<u8>, Wrong> {
        let mut value = Value::default();
        loop {
            skip_white(source)?;
            match source.peek() {
                Some(b'{') => value.quoted(source, b'}')?,
                Some(b'"') => value.quoted(source, b'"')?,
                Some(byte) if byte.is_ascii_digit() => {
                    let number = source.take_until(|byte| !byte.is_ascii_digit());
                    value.append(&source.line[number]);
                }
                _ => self.string_name(source, close, usage, &mut value)?,
            }
            skip_white(source)?;
            if source.peek() != Some(b'#') {
                return Ok(value.0);
            }
            source.at += 1;
        }
    }

    fn string_name(
        &mut self,
        source: &mut Source,
        close: u8,
        usage: Use<'_>,
        value: &mut Value,
    ) -> Result<(), Wrong> {
        let name = take_name(source, "a field part", &[b',', b'#', close])?;
        if matches!(usage, Use::Skip) {
            return Ok(());
        }
        let name = source.lower(name);
        let problem = match (usage, self.strings.get(&name).cloned()) {
            (Use::Define(own), _) if own == name => "used in its own definition",
            (_, Some(text)) => return self.append(value, &text),
            (_, None) => "undefined",
        };
        let text = [
            b"string name \"",
            &name[..],
            b"\" is ",
            problem.as_bytes(),
            b"\n",
        ];
        self.report.warning(&text.concat(), source.place());
        Ok(())
    }
}

/// A value in which white space has been reduced to single spaces.
#[derive(Default)]
struct Value(Vec<u8>);

impl Value {
    fn push(&mut self, byte: u8) {
        if !chars::is_white(byte) {
            self.0.push(byte);
        } else if self.0.last() != Some(&b' ') {
            self.0.push(b' ');
        }
    }

    fn append(&mut self, text: &[u8]) {
        for &byte in text {
            self.push(byte);
        }
    }

    /// Reads `{...}` or `"..."`, which may go over several lines.
    fn quoted(&mut self, source: &mut Source, end: u8) -> Result<(), Wrong> {
        source.at += 1;
        let mut depth = 0;
        loop {
            let Some(byte) = source.peek() else {
                self.push(b' ');
                next_line(source)?;
                continue;
            };
            match byte {
                _ if byte == end && depth == 0 => {
                    source.at += 1;
                    return Ok(());
                }
                b'{' => depth += 1,
                b'}' if depth == 0 => return wrong("Unbalanced braces"),
                b'}' => depth -= 1,
                _ => {}
            }
            self.push(byte);
            source.at += 1;
        }
    }
}

fn next_line(source: &mut Source) -> Result<(), Wrong> {
    match source.next_line() {
        true => Ok(()),
        false => wrong("Illegal end of database file"),
    }
}

fn skip_white(source: &mut Source) -> Result<(), Wrong> {
    loop {
        source.skip_white();
        if source.peek().is_some() {
            return Ok(());
        }
        next_line(source)?;
    }
}

/// Reads a name that must end at white space or one of `ends`.
fn take_name(source: &mut Source, what: &str, ends: &[u8]) -> Result<Range<usize>, Wrong> {
    let name = source.take_name();
    match source.peek() {
        _ if name.is_empty() => wrong(format!("You're missing {what}")),
        Some(byte) if !chars::is_white(byte) && !ends.contains(&byte) => {
            let text = [
                b"\"",
                &[byte][..],
                b"\" immediately follows ",
                what.as_bytes(),
            ];
            wrong(text.concat())
        }
        _ => Ok(name),
    }
}

/// Reads `{` or `(` and returns the byte that will end the entry.
fn open(source: &mut Source) -> Result<u8, Wrong> {
    skip_white(source)?;
    let close = match source.peek() {
        Some(b'{') => b'}',
        Some(b'(') => b')',
        _ => return wrong("I was expecting a `{' or a `('"),
    };
    source.at += 1;
    Ok(close)
}

fn expect_equals(source: &mut Source) -> Result<(), Wrong> {
    skip_white(source)?;
    if source.peek() != Some(b'=') {
        return wrong("I was expecting an \"=\"");
    }
    source.at += 1;
    Ok(())
}

fn expect_close(source: &mut Source, close: u8, command: &str) -> Result<(), Wrong> {
    if source.peek() != Some(close) {
        let close = char::from(close);
        return wrong(format!("Missing \"{close}\" in {command} command"));
    }
    source.at += 1;
    Ok(())
}
