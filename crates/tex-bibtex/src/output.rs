//! Lines of the `.bbl` file.

use std::ops::Range;

use crate::chars;

/// Longer lines are broken.
const WIDTH: usize = 79;
/// Lines do not get shorter than this. The indentation of continued lines is less.
const SHORTEST: usize = 3;

pub struct Output<'a> {
    file: &'a mut Vec<u8>,
    line: Vec<u8>,
    limit: usize,
    /// Something did not fit.
    full: bool,
}

impl<'a> Output<'a> {
    pub fn new(file: &'a mut Vec<u8>, limit: usize) -> Self {
        Self {
            file,
            line: Vec::new(),
            limit,
            full: false,
        }
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    fn has_room(&mut self, size: usize) -> bool {
        self.full |= self.file.len() + self.line.len() + size > self.limit;
        !self.full
    }

    /// Length of the line that is not written yet.
    pub fn pending(&self) -> usize {
        self.line.len()
    }

    pub fn write(&mut self, text: &[u8]) {
        if !self.has_room(text.len()) {
            return;
        }
        self.line.extend_from_slice(text);
        let mut start = 0;
        while self.line.len() - start > WIDTH
            && let Some((end, rest)) = place_to_break(&self.line[start..])
        {
            self.finish_line(start..start + end);
            // The two spaces go over the end of the line before, which is longer.
            start += rest - 2;
            self.line[start..start + 2].copy_from_slice(b"  ");
        }
        self.line.drain(..start);
    }

    fn finish_line(&mut self, line: Range<usize>) {
        let is_empty = line.is_empty();
        let text = chars::trim_end(&self.line[line]);
        // A line of nothing but spaces disappears.
        if is_empty || !text.is_empty() {
            self.file.extend_from_slice(text);
            self.file.push(b'\n');
        }
    }

    pub fn new_line(&mut self) {
        if !self.has_room(1) {
            return;
        }
        self.finish_line(0..self.line.len());
        self.line.clear();
    }
}

/// The end of the first line and the start of the rest.
fn place_to_break(line: &[u8]) -> Option<(usize, usize)> {
    let is_white = |&at: &usize| chars::is_white(line[at]);
    if let Some(at) = (SHORTEST..=WIDTH).rev().find(is_white) {
        return Some((at, at + 1));
    }
    let end = (WIDTH + 1..line.len()).find(is_white)?;
    let rest = (end..line.len()).find(|at| !is_white(at));
    Some((end, rest.unwrap_or(line.len())))
}
