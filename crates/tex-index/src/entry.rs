//! Reads the entries of `.idx`, `.glo` and similar files.

use std::cell::Cell;

use crate::page::{Page, Reader};
use crate::report::{Dots, Report, Severity};
use crate::source::Source;
use crate::style::Style;

/// Longest key, with its levels and its encapsulator, and longest page number.
const MAX_KEY: usize = 10_240;
const MAX_PAGE: usize = 99;
const MAX_KEYWORD: usize = 1024;
/// Entries for one dot in the transcript.
pub const DOT: u64 = 1000;

pub const LEVELS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    None,
    Open,
    Close,
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// The text that decides about the order, for each level.
    pub key: [Vec<u8>; LEVELS],
    /// What is printed, if it is something else.
    pub actual: [Vec<u8>; LEVELS],
    /// The first key was followed by a separator, even if its field was empty.
    pub has_separator: bool,
    pub range: Range,
    pub encap: Vec<u8>,
    pub page: Page,
    /// Marked when the sort compares this entry with an equivalent one.
    pub duplicate: Cell<bool>,
    pub file: usize,
    pub line: usize,
}

impl Entry {
    /// What is printed for a level.
    pub fn text(&self, level: usize) -> &[u8] {
        match self.actual[level].is_empty() {
            true => &self.key[level],
            false => &self.actual[level],
        }
    }
}

pub struct Scanner<'a> {
    pub style: &'a Style,
    /// A one-letter page number can depend on the preceding input file.
    pub pages: Reader<'a>,
    pub compress: bool,
    pub report: &'a mut Report,
    pub entries: Vec<Entry>,
}

/// An error in a line: the text for the transcript.
type Problem = Vec<u8>;

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

impl Scanner<'_> {
    /// Reads one file. Returns the numbers of its good and its bad entries.
    pub fn read(&mut self, file: usize, name: &str, data: &[u8]) -> (u64, u64) {
        self.report
            .print(format!("Scanning input file {name}...").as_bytes());
        let mut source = Source::new(data);
        let mut dots = Dots::new(DOT);
        let mut unfinished = false;
        let mut rejected = 0;
        let mut line = 0;
        while source.peek().is_some() {
            line += 1;
            let mut entry = match self.line(&mut source, &mut unfinished) {
                Ok(None) => continue,
                Ok(Some(entry)) => entry,
                Err(text) => {
                    rejected += 1;
                    self.report
                        .note(Severity::Error, &text, Some((name, source.line.max(1))));
                    let head = format!("!! Input index error (file = {name}, line = {line}):");
                    self.report.message(&head, &text);
                    continue;
                }
            };
            (entry.file, entry.line) = (file, line);
            self.entries.push(entry);
            dots.step(self.report);
        }
        // A keyword cut off at EOF counts in the summary without producing
        // an entry or a progress dot. Never pass a missing entry to the sort.
        let accepted = dots.count() + u64::from(unfinished);
        let summary = format!("done ({accepted} entries accepted, {rejected} rejected).\n");
        self.report.print(summary.as_bytes());
        (accepted, rejected)
    }

    /// Reads a line. An entry can have several if their ends are quoted.
    fn line(
        &mut self,
        source: &mut Source<'_>,
        unfinished: &mut bool,
    ) -> Result<Option<Entry>, Problem> {
        let mut keyword = Vec::new();
        loop {
            let eof = source.peek().is_none();
            match next(source) {
                None if eof => {
                    *unfinished = !keyword.is_empty();
                    return Ok(None);
                }
                None if keyword.is_empty() => return Ok(None),
                None => return Err(b"Missing arguments -- need two (premature LFD).\n".to_vec()),
                Some(byte) if is_blank(byte) => {}
                Some(byte) if byte == self.style.arg_open && !keyword.is_empty() => break,
                Some(byte) => {
                    keyword.push(byte);
                    if keyword.len() > MAX_KEYWORD {
                        keyword.truncate(MAX_KEYWORD);
                        source.skip_line();
                        let end = format!(" too long (max {MAX_KEYWORD}).\n");
                        return Err([b"Index keyword ", &keyword[..], end.as_bytes()].concat());
                    }
                }
            }
        }
        if keyword != self.style.keyword {
            source.skip_line();
            return Err([b"Unknown index keyword ", &keyword[..], b".\n"].concat());
        }
        let key = self.key(source)?;
        source.take_until(|byte| !is_blank(byte));
        if source.peek().is_none() {
            *unfinished = true;
            return Ok(None);
        }
        let page = self.page(source)?;
        let mut entry = self.split(&key)?;
        entry.page = self.pages.read(&page)?;
        Ok(Some(entry))
    }

    /// Reads the first argument, from behind its opening brace.
    fn key(&mut self, source: &mut Source<'_>) -> Result<Vec<u8>, Problem> {
        let mut key = Vec::new();
        let mut depth = 0;
        let style = self.style;
        loop {
            // MakeIndex goes on at the end of the file until the argument is too long.
            let is_end = source.peek().is_none();
            let Some(byte) = next(source) else {
                return Err(match is_end {
                    true => format!("First argument too long (max {MAX_KEY}).\n").into_bytes(),
                    false => b"Incomplete first argument (premature LFD).\n".to_vec(),
                });
            };
            if byte == style.quote || byte == style.escape {
                key.push(byte);
                match source.next() {
                    Some(byte) => key.push(byte),
                    None => key.resize(MAX_KEY, 0),
                }
            } else {
                if byte == style.arg_open {
                    depth += 1;
                } else if byte == style.arg_close {
                    if depth == 0 {
                        return Ok(key);
                    }
                    depth -= 1;
                }
                key.push(byte);
            }
            if key.len() >= MAX_KEY {
                source.skip_line();
                return Err(format!("First argument too long (max {MAX_KEY}).\n").into_bytes());
            }
        }
    }

    /// Reads the second argument to the end of the line.
    fn page(&mut self, source: &mut Source<'_>) -> Result<Vec<u8>, Problem> {
        let illegal = |source: &mut Source<'_>, which: &[u8], byte: u8| {
            source.skip_line();
            [
                b"No ",
                which,
                b" delimiter for second argument (illegal character `",
                &[byte],
                b"').\n",
            ]
            .concat()
        };
        match next(source) {
            None => return Err(b"Missing arguments -- need two (premature LFD).\n".to_vec()),
            Some(byte) if byte == self.style.arg_open => {}
            Some(byte) => return Err(illegal(source, b"opening", byte)),
        }
        let mut page = Vec::new();
        let mut is_over = false;
        loop {
            let is_end = source.peek().is_none();
            let Some(byte) = next(source) else {
                return Err(match is_end {
                    true => format!("Second argument too long (max {MAX_PAGE}).\n").into_bytes(),
                    false => b"Incomplete second argument (premature LFD).\n".to_vec(),
                });
            };
            if byte == self.style.arg_close {
                break;
            }
            if is_blank(byte) {
                is_over |= !page.is_empty();
                continue;
            }
            if is_over {
                source.skip_line();
                return Err(b"Illegal space within numerals in second argument.\n".to_vec());
            }
            page.push(byte);
            if page.len() >= MAX_PAGE {
                source.skip_line();
                return Err(format!("Second argument too long (max {MAX_PAGE}).\n").into_bytes());
            }
        }
        loop {
            match next(source) {
                None => return Ok(page),
                Some(byte) if is_blank(byte) => {}
                Some(byte) => return Err(illegal(source, b"closing", byte)),
            }
        }
    }

    /// Splits the first argument into levels, printed texts and encapsulator.
    fn split(&self, key: &[u8]) -> Result<Entry, Problem> {
        let style = self.style;
        let mut entry = Entry {
            key: Default::default(),
            actual: Default::default(),
            has_separator: false,
            range: Range::None,
            encap: Vec::new(),
            page: Page::default(),
            duplicate: Cell::new(false),
            file: 0,
            line: 0,
        };
        let mut level = 0;
        let (mut is_actual, mut is_encap) = (false, false);
        let mut at = 0;
        while let Some(&byte) = key.get(at) {
            at += 1;
            let field = match (is_encap, is_actual) {
                (true, _) => &mut entry.encap,
                (_, true) => &mut entry.actual[level],
                _ => &mut entry.key[level],
            };
            if byte == style.quote {
                field.extend(key.get(at));
                at += 1;
            } else if byte == style.escape {
                // Only a quote or another escape loses its special meaning.
                // In particular an escaped level separator still splits the key.
                field.push(byte);
                if let Some(&next) = key.get(at)
                    && (next == style.quote || next == style.escape)
                {
                    field.push(next);
                    at += 1;
                }
            } else if self.compress && is_blank(byte) {
                if field.last().is_some_and(|&last| last != b' ') {
                    field.push(b' ');
                }
            } else if byte == style.encap || byte == style.actual || byte == style.level {
                let is_extra = is_encap
                    || byte == style.actual && is_actual
                    || byte == style.level && level + 1 == LEVELS;
                if is_extra {
                    let place = format!("' at position {at} of first argument.\n");
                    return Err([b"Extra `", &[byte][..], place.as_bytes()].concat());
                }
                if byte == style.encap {
                    is_encap = true;
                } else if byte == style.actual {
                    is_actual = true;
                } else {
                    level += 1;
                    is_actual = false;
                }
            } else {
                field.push(byte);
            }
        }
        entry.has_separator = level != 0 || is_actual || is_encap;
        if self.compress {
            let fields = entry.key.iter_mut().chain(&mut entry.actual);
            for field in fields.chain([&mut entry.encap]) {
                field.pop_if(|last| *last == b' ');
            }
        }
        for level in 0..LEVELS {
            let is_needed = level == 0
                || !entry.actual[level].is_empty()
                || entry.key[level + 1..].iter().any(|key| !key.is_empty());
            if entry.key[level].is_empty() && is_needed {
                return Err(b"Illegal null field.\n".to_vec());
            }
        }
        match entry.encap.first() {
            Some(&byte) if byte == style.range_open => entry.range = Range::Open,
            Some(&byte) if byte == style.range_close => entry.range = Range::Close,
            _ => {}
        }
        if entry.range != Range::None {
            entry.encap.remove(0);
        }
        Ok(entry)
    }
}

/// The next byte of the line, or `None` at its end, which is taken as well.
fn next(source: &mut Source<'_>) -> Option<u8> {
    if source.is_line_end() {
        source.skip_line();
        return None;
    }
    source.next()
}
