//! The messages: as the text of a `.blg` file and as a list.

use crate::chars;
use crate::source::Source;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warning,
    Error,
    /// Ended the run.
    Fatal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub severity: Severity,
    /// The first part of what is in the `.blg` file, without the place.
    pub text: String,
    /// The file and line that were being read. For messages of a running style this is
    /// the command in the `.bst` file.
    pub file: Option<String>,
    pub line: Option<usize>,
}

/// Why a run ended early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Steps(u64),
    /// More nested calls than this.
    Calls(usize),
    Memory(usize),
    Output(usize),
}

pub struct Report {
    log: Vec<u8>,
    messages: Vec<Message>,
    /// Bytes of `messages`.
    messages_size: usize,
    warnings: usize,
    errors: usize,
    limit: usize,
    /// Something did not fit.
    full: bool,
}

/// Where something happened.
#[derive(Clone, Copy)]
pub enum Place<'a> {
    None,
    Line {
        file: &'a [u8],
        /// As BibTeX counts, which takes CR LF for two line ends.
        number: usize,
        real_number: usize,
    },
    /// The end of a file.
    File(&'a [u8]),
}

impl Report {
    pub fn new(limit: usize) -> Self {
        let mut report = Self {
            log: Vec::new(),
            messages: Vec::new(),
            messages_size: 0,
            warnings: 0,
            errors: 0,
            limit,
            full: false,
        };
        report.line(b"This is BibTeX, Version 0.99d (latexd)");
        report
    }

    fn has_room(&mut self, size: usize) -> bool {
        let used = self.log.len().saturating_add(self.messages_size);
        self.full |= used.saturating_add(size) > self.limit;
        !self.full
    }

    pub fn print(&mut self, text: &[u8]) {
        if self.has_room(text.len()) {
            self.log.extend_from_slice(text);
        }
    }

    pub fn line(&mut self, text: &[u8]) {
        self.print(text);
        self.print(b"\n");
    }

    /// The messages must not grow without end.
    pub fn check_size(&self) -> Result<(), Stop> {
        match self.full {
            true => Err(Stop::Output(self.limit)),
            false => Ok(()),
        }
    }

    fn note(&mut self, severity: Severity, text: &[u8], place: Place<'_>) {
        if !self.has_room(size_of::<Message>() + text.len()) {
            return;
        }
        let (file, line) = match place {
            Place::None => (None, None),
            Place::Line {
                file, real_number, ..
            } => (Some(file), Some(real_number)),
            Place::File(file) => (Some(file), None),
        };
        let message = Message {
            severity,
            text: String::from_utf8_lossy(chars::trim(text)).into_owned(),
            file: file.map(|name| String::from_utf8_lossy(name).into_owned()),
            line,
        };
        let texts = message.text.len() + message.file.as_ref().map_or(0, String::len);
        self.messages_size += size_of::<Message>() + texts;
        self.messages.push(message);
        match severity {
            Severity::Warning => self.warnings += 1,
            _ => self.errors += 1,
        }
    }

    /// `text` ends with a line feed if the place goes on a line of its own.
    pub fn error(&mut self, text: &[u8], place: Place<'_>) {
        self.note(Severity::Error, text, place);
        self.print(text);
        self.place(b"---", place);
    }

    /// See `error`.
    pub fn warning(&mut self, text: &[u8], place: Place<'_>) {
        self.note(Severity::Warning, text, place);
        self.print(b"Warning--");
        self.print(text);
        self.place(b"--", place);
    }

    /// A message of the running style.
    pub fn execution(&mut self, severity: Severity, text: &[u8], place: Place<'_>) {
        self.note(severity, text, place);
        let dashes: &[u8] = match severity {
            Severity::Warning => {
                self.print(b"Warning--");
                b"--"
            }
            _ => b"---",
        };
        self.line(text);
        self.print(b"while executing");
        self.place(dashes, place);
    }

    fn place(&mut self, dashes: &[u8], place: Place<'_>) {
        match place {
            Place::None => {}
            Place::Line { file, number, .. } => {
                self.print(dashes);
                self.print(format!("line {number} of file ").as_bytes());
                self.print(file);
            }
            Place::File(file) => {
                self.print(dashes);
                self.print(b"while reading file ");
                self.print(file);
            }
        }
        self.line(b"");
    }

    /// Shows the current line, broken where the reader is.
    pub fn context(&mut self, source: &Source) {
        let (before, after) = source.line.split_at(source.at.min(source.line.len()));
        self.print(b" : ");
        self.visible(before);
        self.line(b"");
        self.print(b" : ");
        self.print(&vec![b' '; before.len()]);
        self.visible(after);
        self.line(b"");
        if before.iter().all(|&byte| chars::is_white(byte)) {
            self.line(b"(Error may have been on previous line)");
        }
    }

    /// Tabulators would move the second line of a context away from its place.
    fn visible(&mut self, text: &[u8]) {
        let shown = text.iter().map(|&byte| match chars::is_white(byte) {
            true => b' ',
            false => byte,
        });
        let shown: Vec<u8> = shown.collect();
        self.print(&shown);
    }

    pub fn finish(mut self, result: Result<(), Stop>) -> (Vec<u8>, Vec<Message>, Option<Severity>) {
        if let Err(stop) = &result {
            let text = match stop {
                Stop::Steps(limit) => format!("The style did not end after {limit} steps"),
                Stop::Calls(limit) => format!("Functions call each other {limit} times"),
                Stop::Memory(limit) => format!("The strings need more than {limit} bytes"),
                Stop::Output(limit) => format!("The output is longer than {limit} bytes"),
            };
            (self.limit, self.full) = (usize::MAX, false);
            self.note(Severity::Fatal, text.as_bytes(), Place::None);
            if !self.log.ends_with(b"\n") {
                self.line(b"");
            }
            self.line(text.as_bytes());
        }
        let summary = match (result.is_err(), self.errors, self.warnings) {
            (true, ..) => "(That was a fatal error)".to_owned(),
            (_, 0, 0) => String::new(),
            (_, 0, 1) => "(There was 1 warning)".to_owned(),
            (_, 0, count) => format!("(There were {count} warnings)"),
            (_, 1, _) => "(There was 1 error message)".to_owned(),
            (_, count, _) => format!("(There were {count} error messages)"),
        };
        if !summary.is_empty() {
            self.line(summary.as_bytes());
        }
        let worst = self.messages.iter().map(|message| message.severity).max();
        (self.log, self.messages, worst)
    }
}
