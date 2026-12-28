//! A file that is read line by line.

use std::ops::Range;
use std::sync::Arc;

use crate::chars;
use crate::report::Place;

pub struct Source {
    pub name: Vec<u8>,
    data: Arc<[u8]>,
    next: usize,
    /// The current line without white space at its end. Names are changed to lower case
    /// in place, which the messages show.
    pub line: Vec<u8>,
    /// Position in `line`.
    pub at: usize,
    number: usize,
    /// The number of the line in an editor.
    real_number: usize,
}

impl Source {
    pub fn new(name: Vec<u8>, data: Arc<[u8]>) -> Self {
        Self {
            name,
            data,
            next: 0,
            line: Vec::new(),
            at: 0,
            number: 0,
            real_number: 0,
        }
    }

    /// Goes to the next line. False at the end of the file; then the last line stays, for
    /// messages.
    pub fn next_line(&mut self) -> bool {
        let rest = &self.data[self.next..];
        if rest.is_empty() {
            self.at = self.line.len();
            return false;
        }
        self.line.clear();
        self.at = 0;
        // To BibTeX, CR LF are the ends of two lines.
        let end = rest.iter().position(|byte| b"\n\r".contains(byte));
        let end = end.unwrap_or(rest.len());
        self.line.extend_from_slice(chars::trim_end(&rest[..end]));
        self.number += 1;
        let after_cr = self.next > 0 && self.data[self.next - 1] == b'\r';
        self.real_number += usize::from(!(after_cr && rest[0] == b'\n'));
        self.next = self.data.len().min(self.next + end + 1);
        true
    }

    /// True if the current line is the last one.
    pub fn is_last_line(&self) -> bool {
        self.next == self.data.len()
    }

    pub fn place(&self) -> Place<'_> {
        Place::Line {
            file: &self.name,
            number: self.number,
            real_number: self.real_number,
        }
    }

    pub fn peek(&self) -> Option<u8> {
        self.line.get(self.at).copied()
    }

    /// Goes to the first byte for which `stop` is true and returns what is before it.
    pub fn take_until(&mut self, stop: impl Fn(u8) -> bool) -> Range<usize> {
        let start = self.at;
        let rest = &self.line[start..];
        self.at += rest
            .iter()
            .position(|&byte| stop(byte))
            .unwrap_or(rest.len());
        start..self.at
    }

    pub fn skip_white(&mut self) {
        self.take_until(|byte| !chars::is_white(byte));
    }

    /// Goes behind a name. The range is empty if there is none here.
    pub fn take_name(&mut self) -> Range<usize> {
        match self.peek() {
            Some(b'0'..=b'9') => self.at..self.at,
            _ => self.take_until(|byte| !chars::is_name(byte)),
        }
    }

    /// Changes a part of the line to lower case.
    pub fn lower(&mut self, range: Range<usize>) -> Vec<u8> {
        self.line[range.clone()].make_ascii_lowercase();
        self.line[range].to_vec()
    }
}
