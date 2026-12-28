//! Reads what LaTeX wrote for BibTeX into the `.aux` files.

use std::collections::HashMap;
use std::sync::Arc;

use crate::FileKind;
use crate::chars;
use crate::files::Files;
use crate::report::{Place, Report, Stop};
use crate::source::Source;

/// A style or database file.
pub struct Named {
    pub name: Vec<u8>,
    pub data: Arc<[u8]>,
}

/// What all `.aux` files say together.
#[derive(Default)]
pub struct Citations {
    pub keys: Vec<Vec<u8>>,
    /// Keys in lower case, with their place in `keys`.
    pub known: HashMap<Vec<u8>, usize>,
    /// `\citation{*}` came after so many keys.
    pub all_after: Option<usize>,
    pub databases: Vec<Named>,
    pub style: Option<Named>,
}

struct Reader<'r, 'a, 'b> {
    found: Citations,
    files: &'r mut Files<'a, 'b>,
    report: &'r mut Report,
    /// The files that are being read; each one includes the next.
    open: Vec<Source>,
    /// The names of all `.aux` files so far.
    names: Vec<Vec<u8>>,
    /// The names of the databases as in the document.
    databases: Vec<Vec<u8>>,
    citation_seen: bool,
    data_seen: bool,
    style_seen: bool,
}

/// An error in the current command: the message, and whether its place goes on a line
/// of its own.
struct Wrong(Vec<u8>, bool);

fn wrong(text: impl Into<Vec<u8>>) -> Wrong {
    Wrong(text.into(), false)
}

fn wrong_file(text: &str, name: &[u8]) -> Wrong {
    Wrong([text.as_bytes(), name].concat(), true)
}

/// `None` if there is no style that could run.
pub fn read(
    aux: &str,
    files: &mut Files<'_, '_>,
    report: &mut Report,
) -> Result<Option<Citations>, Stop> {
    let mut name = aux.as_bytes().to_vec();
    if !name.ends_with(b".aux") {
        name.extend_from_slice(b".aux");
    }
    let Some(data) = files.read(&name, FileKind::Aux) else {
        let text = [b"I couldn't open file name `", &name[..], b"'"].concat();
        report.error(&text, Place::None);
        return Ok(None);
    };
    report.line(&[b"The top-level auxiliary file: ", &name[..]].concat());
    let mut reader = Reader {
        found: Citations::default(),
        files,
        report,
        open: vec![Source::new(name.clone(), data)],
        names: vec![name],
        databases: Vec::new(),
        citation_seen: false,
        data_seen: false,
        style_seen: false,
    };
    reader.read_lines()?;
    reader.report_missing_parts();
    let citations = reader.found;
    Ok(citations.style.is_some().then_some(citations))
}

impl Reader<'_, '_, '_> {
    fn read_lines(&mut self) -> Result<(), Stop> {
        while let Some(source) = self.open.last_mut() {
            if !source.next_line() {
                self.open.pop();
                continue;
            }
            // The command may open another file.
            let level = self.open.len() - 1;
            if let Err(Wrong(mut text, own_line)) = self.command() {
                if own_line {
                    text.push(b'\n');
                }
                let source = &self.open[level];
                self.report.error(&text, source.place());
                self.report.context(source);
                self.report
                    .line(b"I'm skipping whatever remains of this command");
                self.report.check_size()?;
            }
        }
        Ok(())
    }

    fn command(&mut self) -> Result<(), Wrong> {
        let Some(source) = self.open.last_mut() else {
            return Ok(());
        };
        let name = source.take_until(|byte| byte == b'{');
        if source.peek().is_none() {
            return Ok(());
        }
        match &source.line[name] {
            b"\\citation" => {
                self.citation_seen = true;
                self.arguments(b',', Self::cite)
            }
            b"\\bibdata" => {
                if std::mem::replace(&mut self.data_seen, true) {
                    return Err(wrong("Illegal, another \\bibdata command"));
                }
                self.arguments(b',', Self::open_database)
            }
            b"\\bibstyle" => {
                if std::mem::replace(&mut self.style_seen, true) {
                    return Err(wrong("Illegal, another \\bibstyle command"));
                }
                self.arguments(b'}', Self::open_style)
            }
            b"\\@input" => self.arguments(b'}', Self::include),
            _ => Ok(()),
        }
    }

    /// Calls `each` for the parts of `{...}` between separators.
    fn arguments(
        &mut self,
        separator: u8,
        each: fn(&mut Self, Vec<u8>) -> Result<(), Wrong>,
    ) -> Result<(), Wrong> {
        let level = self.open.len() - 1;
        loop {
            let source = &mut self.open[level];
            source.at += 1;
            let part = source
                .take_until(|byte| byte == b'}' || byte == separator || chars::is_white(byte));
            let part = source.line[part].to_vec();
            match source.peek() {
                None => return Err(wrong("No \"}\"")),
                Some(b'}') => {
                    if source.at + 1 < source.line.len() {
                        return Err(wrong("Stuff after \"}\""));
                    }
                    return each(self, part);
                }
                Some(byte) if chars::is_white(byte) => {
                    return Err(wrong("White space in argument"));
                }
                Some(_) => each(self, part)?,
            }
        }
    }

    fn cite(&mut self, key: Vec<u8>) -> Result<(), Wrong> {
        if key == b"*" {
            if self.found.all_after.is_some() {
                return Err(Wrong(
                    b"Multiple inclusions of entire database".to_vec(),
                    true,
                ));
            }
            self.found.all_after = Some(self.found.keys.len());
            return Ok(());
        }
        let lower = key.to_ascii_lowercase();
        if let Some(&index) = self.found.known.get(&lower) {
            let old = &self.found.keys[index];
            if *old != key {
                let text = [
                    b"Case mismatch error between cite keys ",
                    &key[..],
                    b" and ",
                    old,
                ];
                return Err(Wrong(text.concat(), true));
            }
            return Ok(());
        }
        self.found.known.insert(lower, self.found.keys.len());
        self.found.keys.push(key);
        Ok(())
    }

    fn open_database(&mut self, written: Vec<u8>) -> Result<(), Wrong> {
        let mut name = written.clone();
        if !name.ends_with(b".bib") {
            name.extend_from_slice(b".bib");
        }
        // To BibTeX `b` and `b.bib` are different files here.
        if self.databases.contains(&written) {
            let text = "This database file appears more than once: ";
            return Err(wrong_file(text, &name));
        }
        let Some(data) = self.files.read(&name, FileKind::Bib) else {
            return Err(wrong_file("I couldn't open database file ", &name));
        };
        self.databases.push(written);
        self.found.databases.push(Named { name, data });
        Ok(())
    }

    fn open_style(&mut self, name: Vec<u8>) -> Result<(), Wrong> {
        let long = [&name[..], b".bst"].concat();
        let mut order = [&long, &name];
        if name.ends_with(b".bst") {
            order.reverse();
        }
        let mut data = None;
        for name in order.into_iter().filter(|name| !name.is_empty()) {
            data = data.or_else(|| self.files.read(name, FileKind::Bst));
        }
        let Some(data) = data else {
            return Err(wrong_file("I couldn't open style file ", &long));
        };
        self.report.line(&[b"The style file: ", &long[..]].concat());
        self.found.style = Some(Named { name: long, data });
        Ok(())
    }

    fn include(&mut self, name: Vec<u8>) -> Result<(), Wrong> {
        if !name.ends_with(b".aux") {
            let text = [&name[..], b" has a wrong extension"].concat();
            return Err(wrong(text));
        }
        if self.names.contains(&name) {
            return Err(wrong_file("Already encountered file ", &name));
        }
        self.names.push(name.clone());
        let Some(data) = self.files.read(&name, FileKind::Aux) else {
            return Err(wrong_file("I couldn't open auxiliary file ", &name));
        };
        let level = self.open.len();
        let text = format!("A level-{level} auxiliary file: ");
        self.report.line(&[text.as_bytes(), &name].concat());
        self.open.push(Source::new(name, data));
        Ok(())
    }

    fn report_missing_parts(&mut self) {
        let Citations { keys, .. } = &self.found;
        let name = self.names[0].clone();
        let mut missing = |text: &str| {
            let text = format!("I found no {text}");
            self.report.error(text.as_bytes(), Place::File(&name));
        };
        if !self.citation_seen {
            missing("\\citation commands");
        } else if keys.is_empty() && self.found.all_after.is_none() {
            missing("cite keys");
        }
        if !self.data_seen {
            missing("\\bibdata command");
        } else if self.found.databases.is_empty() {
            missing("database files");
        }
        if !self.style_seen {
            missing("\\bibstyle command");
        } else if self.found.style.is_none() {
            missing("style file");
        }
    }
}
