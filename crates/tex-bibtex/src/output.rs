//! Lines of the `.bbl` file.

use crate::chars;

/// Longer lines are broken.
const WIDTH: usize = 79;
/// Lines do not get shorter than this. The indentation of continued lines is less.
const SHORTEST: usize = 3;

pub struct Output<'a> {
    file: &'a mut Vec<u8>,
    line: Vec<u8>,
}

impl<'a> Output<'a> {
    pub fn new(file: &'a mut Vec<u8>) -> Self {
        Self {
            file,
            line: Vec::new(),
        }
    }

    pub fn size(&self) -> usize {
        self.file.len() + self.line.len()
    }

    /// Length of the line that is not written yet.
    pub fn pending(&self) -> usize {
        self.line.len()
    }

    pub fn write(&mut self, text: &[u8]) {
        self.line.extend_from_slice(text);
        while self.line.len() > WIDTH {
            let Some((end, rest)) = self.place_to_break() else {
                return;
            };
            self.finish_line(end);
            self.line.splice(..rest, *b"  ");
        }
    }

    /// The end of the first line and the start of the rest.
    fn place_to_break(&self) -> Option<(usize, usize)> {
        let is_white = |&at: &usize| chars::is_white(self.line[at]);
        if let Some(at) = (SHORTEST..=WIDTH).rev().find(is_white) {
            return Some((at, at + 1));
        }
        let end = (WIDTH + 1..self.line.len()).find(is_white)?;
        let rest = (end..self.line.len()).find(|at| !is_white(at));
        Some((end, rest.unwrap_or(self.line.len())))
    }

    fn finish_line(&mut self, end: usize) {
        let text = chars::trim_end(&self.line[..end]);
        self.file.extend_from_slice(text);
        self.file.push(b'\n');
    }

    pub fn new_line(&mut self) {
        // A line of nothing but spaces disappears.
        if self.line.is_empty() || !chars::trim_end(&self.line).is_empty() {
            self.finish_line(self.line.len());
        }
        self.line.clear();
    }
}
