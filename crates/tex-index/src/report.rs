//! The messages: as the text of a transcript (`.ilg` file) and as a list.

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
    pub text: String,
    /// The style or the index file that the message is about.
    pub file: Option<String>,
    pub line: Option<usize>,
}

pub struct Report {
    log: Vec<u8>,
    messages: Vec<Message>,
    /// Bytes of `messages`.
    messages_size: usize,
    limit: usize,
    full: bool,
    /// The next message starts on the current line.
    is_line_free: bool,
}

/// Something is written to the transcript after each group of this size.
#[derive(Clone, Copy)]
pub struct Dots {
    every: u64,
    count: u64,
}

impl Dots {
    pub fn new(every: u64) -> Self {
        Self { every, count: 0 }
    }

    pub fn step(&mut self, report: &mut Report) {
        if self.count.is_multiple_of(self.every) {
            report.print(b".");
        }
        // Also if there was no dot: the next message comes after an empty line then.
        report.is_line_free = false;
        self.count += 1;
    }

    pub fn count(&self) -> u64 {
        self.count
    }
}

impl Report {
    pub fn new(limit: usize) -> Self {
        let mut report = Self {
            log: Vec::new(),
            messages: Vec::new(),
            messages_size: 0,
            limit,
            full: false,
            is_line_free: false,
        };
        report.print(b"This is makeindex, version 2.17 (latexd).\n");
        report
    }

    fn has_room(&mut self, size: usize) -> bool {
        let used = self.log.len().saturating_add(self.messages_size);
        self.full |= used.saturating_add(size) > self.limit;
        !self.full
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    pub fn print(&mut self, text: &[u8]) {
        if self.has_room(text.len()) {
            self.log.extend_from_slice(text);
        }
    }

    pub fn note(&mut self, severity: Severity, text: &[u8], place: Option<(&str, usize)>) {
        if !self.has_room(size_of::<Message>() + 2 * text.len()) {
            return;
        }
        let text = String::from_utf8_lossy(text);
        let text = text.trim_end().trim_end_matches('.').to_owned();
        self.messages_size += size_of::<Message>() + text.len();
        self.messages.push(Message {
            severity,
            text,
            file: place.map(|(file, _)| file.to_owned()),
            line: place.map(|(_, line)| line).filter(|&line| line > 0),
        });
    }

    /// Writes a dot for progress.
    pub fn dot(&mut self) {
        self.print(b".");
        self.is_line_free = false;
    }

    /// Writes a message with a head that names the place. `text` has its line end, if it
    /// has one.
    pub fn message(&mut self, head: &str, text: &[u8]) {
        if !self.is_line_free {
            self.print(b"\n");
        }
        self.print(head.as_bytes());
        self.print(b"\n   -- ");
        self.print(text);
        self.is_line_free = true;
    }

    pub fn finish(mut self, fatal: Option<&str>) -> (Vec<u8>, Vec<Message>, Option<Severity>) {
        if let Some(text) = fatal {
            (self.limit, self.full) = (usize::MAX, false);
            self.note(Severity::Fatal, text.as_bytes(), None);
        }
        let worst = self.messages.iter().map(|message| message.severity).max();
        (self.log, self.messages, worst)
    }
}
