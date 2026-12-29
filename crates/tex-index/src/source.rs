//! Reading a file byte by byte.

pub struct Source<'a> {
    data: &'a [u8],
    at: usize,
    /// The number of line ends before `at`.
    pub line: usize,
}

pub fn is_white(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> Source<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            line: 0,
        }
    }

    pub fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    pub fn advance(&mut self) {
        self.next();
    }

    pub fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        self.line += usize::from(byte == b'\n');
        Some(byte)
    }

    pub fn take_until(&mut self, stop: impl Fn(u8) -> bool) -> &'a [u8] {
        let start = self.at;
        while self.peek().is_some_and(|byte| !stop(byte)) {
            self.advance();
        }
        &self.data[start..self.at]
    }

    /// True before a line feed, also with a carriage return before it, and at the end of
    /// the file.
    pub fn is_line_end(&self) -> bool {
        let rest = &self.data[self.at..];
        matches!(rest, [] | [b'\n', ..] | [b'\r'] | [b'\r', b'\n', ..])
    }

    /// Goes behind the end of the line. The end of the file counts as one.
    pub fn skip_line(&mut self) {
        self.take_until(|byte| byte == b'\n');
        if self.next().is_none() {
            self.line += 1;
        }
    }
}
