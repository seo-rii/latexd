//! Indexes and glossaries for LaTeX without an external program.
//!
//! [`run`] does what the program MakeIndex does: it reads the entries that a run of TeX
//! has written (`.idx`, `.glo` and similar files), sorts them, and writes an index with
//! the commands of a style (`.ist` or `.gst` file). The caller supplies all file contents,
//! so this works in a browser as well.
//!
//! This is an independent implementation. It follows the manual page of MakeIndex and,
//! where that is silent, what the installed program was seen to do with test files. No
//! code of MakeIndex is used. `scripts/compare_tex_index.py` compares both programs.
//!
//! Differences on purpose:
//!
//! - [`Limits`] end the work on hostile files.
//! - The options for locales use the order of the bytes, as in the locale `C`.
//! - After a page number with more than ten parts MakeIndex no longer splits the entries
//!   that follow at `!`, `@` and `|`. An empty `page_precedence` makes it crash.

mod entry;
mod options;
mod order;
mod page;
mod report;
mod sort;
mod source;
mod style;
mod write;

use std::sync::Arc;

pub use options::{Command, Options, StartPage, USAGE};
pub use report::{Message, Severity};

/// What a file is for, which decides where to look for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    /// Entries.
    Index,
    Style,
    /// The transcript of TeX, for the number of the last page.
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of the index, and of the messages.
    pub output: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { output: 64 << 20 }
    }
}

/// The names of the files of one index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    /// With their extensions.
    pub inputs: Vec<String>,
    /// For the transcript.
    pub output: String,
    pub transcript: String,
}

/// A file from the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// The name for messages.
    pub path: String,
    pub data: Arc<[u8]>,
}

/// One request for a file. Missing files are listed as well, because the result changes
/// when they appear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRecord {
    pub name: String,
    pub kind: FileKind,
    pub data: Option<Arc<[u8]>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The index. It is empty if there are no entries.
    pub ind: Vec<u8>,
    /// The text of the transcript, the `.ilg` file.
    pub ilg: Vec<u8>,
    pub messages: Vec<Message>,
    /// The worst message, `None` if there was none.
    pub worst: Option<Severity>,
    pub reads: Vec<ReadRecord>,
    pub accepted: u64,
    pub rejected: u64,
}

impl Output {
    /// The exit status that MakeIndex would have. Bad entries do not count.
    pub fn status(&self) -> i32 {
        i32::from(self.worst == Some(Severity::Fatal))
    }
}

/// Gives the contents of a file, or `None` if there is none. The name has its extension.
pub type Read<'a> = dyn FnMut(&str, FileKind) -> Option<File> + 'a;

/// Makes one index.
pub fn run(files: &Files, options: &Options, limits: Limits, read: &mut Read<'_>) -> Output {
    let mut reads = Vec::new();
    let mut read = |name: &str, kind| {
        let file = read(name, kind);
        reads.push(ReadRecord {
            name: name.to_owned(),
            kind,
            data: file.as_ref().map(|file| file.data.clone()),
        });
        file
    };
    let mut report = report::Report::new(limits.output);
    let mut output = Output::default();
    let result = make(files, options, limits, &mut read, &mut report, &mut output);
    (output.ilg, output.messages, output.worst) = report.finish(result.err().as_deref());
    output.reads = reads;
    output
}

fn make(
    files: &Files,
    options: &Options,
    limits: Limits,
    read: &mut Read<'_>,
    report: &mut report::Report,
    output: &mut Output,
) -> Result<(), String> {
    let mut inputs = Vec::new();
    for name in &files.inputs {
        let file = read(name, FileKind::Index);
        inputs.push(file.ok_or_else(|| format!("Input index file {name} not found."))?);
    }
    // The transcript check precedes the banner, even with an empty index.
    let start_page = start_page(files, options, read, report)?;
    report.print(b"This is makeindex, version 2.17 (latexd).\n");
    let mut style = style::Style::default();
    if let Some(name) = &options.style {
        let file = read(name, FileKind::Style)
            .ok_or_else(|| format!("Index style file {name} not found."))?;
        style.read(&file.path, &file.data, report);
    }
    if options.german && style.quote == b'"' {
        return Err("Option -g invalid, quote character must be different from '\"'.".to_owned());
    }
    let names: Vec<String> = inputs.iter().map(|file| file.path.clone()).collect();
    let mut scanner = entry::Scanner {
        style: &style,
        pages: page::Reader::new(&style.page_compositor, &style.page_precedence),
        compress: options.compress,
        report,
        entries: Vec::new(),
    };
    for (index, file) in inputs.iter().enumerate() {
        let (accepted, rejected) = scanner.read(index, &file.path, &file.data);
        output.accepted += accepted;
        output.rejected += rejected;
    }
    let entries = scanner.entries;
    if inputs.len() > 1 {
        let summary = format!(
            "Overall {} files read ({} entries accepted, {} rejected).\n",
            inputs.len(),
            output.accepted,
            output.rejected
        );
        report.print(summary.as_bytes());
    }
    if entries.is_empty() {
        if output.accepted != 0 {
            return Err("No valid index entries collected.".to_owned());
        }
        report.print(format!("Nothing written in {}.\n", files.output).as_bytes());
    } else {
        let entries = sorted(entries, options, report);
        let writer = write::Writer::new(
            &style,
            options,
            report,
            &names,
            &files.output,
            limits.output,
        );
        output.ind = writer.write(&entries, start_page.as_deref());
        report.print(format!("Output written in {}.\n", files.output).as_bytes());
    }
    report.print(format!("Transcript written in {}.\n", files.transcript).as_bytes());
    match report.is_full() {
        true => Err("The messages need too much space".to_owned()),
        false => Ok(()),
    }
}

/// Comparisons for one dot in the transcript.
const COMPARISONS: u64 = 1500;

fn sorted(
    mut entries: Vec<entry::Entry>,
    options: &Options,
    report: &mut report::Report,
) -> Vec<entry::Entry> {
    let rules = order::Rules {
        letters: options.letters,
        german: options.german,
        bytes: options.locale,
    };
    if options.german {
        for entry in &mut entries {
            order::expand_umlauts(entry);
        }
    }
    report.print(b"Sorting entries...");
    let mut dots = report::Dots::new(COMPARISONS);
    // MakeIndex discards the right entry of an equal pair during the sort,
    // unless the left one was already discarded. A range marker can separate
    // two such entries in the final order. Keep both in the sort so that
    // later comparisons and their count are unchanged.
    sort::sort(&mut entries, &mut |a, b| {
        dots.step(report);
        let order = rules.compare(a, b);
        if order.is_eq() && !a.duplicate.get() {
            b.duplicate.set(true);
        }
        order
    });
    report.print(format!("done ({} comparisons).\n", dots.count()).as_bytes());
    entries.retain(|entry| !entry.duplicate.take());
    entries
}

fn start_page(
    files: &Files,
    options: &Options,
    read: &mut Read<'_>,
    report: &mut report::Report,
) -> Result<Option<Vec<u8>>, String> {
    let Some(start) = &options.start_page else {
        return Ok(None);
    };
    if let StartPage::Text(text) = start {
        return Ok(Some(text.as_bytes().to_vec()));
    }
    let input = files.inputs.first().map_or("", String::as_str);
    let name = format!("{}.log", input.strip_suffix(".idx").unwrap_or(input));
    let file =
        read(&name, FileKind::Log).ok_or_else(|| format!("Source log file {name} not found."))?;
    let Some((prefix, last)) = last_page(&file.data) else {
        let warning = format!("Couldn't find any page number in {name}...ignored\n");
        report.print(warning.as_bytes());
        report.note(Severity::Warning, warning.as_bytes(), Some((&name, 0)));
        return Ok(None);
    };
    let next = last.wrapping_add(1);
    let next = match start {
        StartPage::Odd if next % 2 == 0 => next.wrapping_add(1),
        StartPage::Even if next % 2 != 0 => next.wrapping_add(1),
        _ => next,
    };
    let mut number = next.to_string().into_bytes();
    if let Some(byte) = prefix {
        number.insert(0, byte);
    }
    Ok(Some(number))
}

/// The last bracket followed immediately by a digit. Only a bracket at
/// byte zero can also introduce leading spaces and a one-byte prefix.
fn last_page(log: &[u8]) -> Option<(Option<u8>, i32)> {
    let mut prefix = None;
    let part = if let Some(at) = log
        .windows(2)
        .rposition(|w| w[0] == b'[' && w[1].is_ascii_digit())
    {
        &log[at + 1..]
    } else {
        let mut part = log.strip_prefix(b"[")?;
        while let Some(rest) = part.strip_prefix(b" ") {
            part = rest;
        }
        let (&first, rest) = part.split_first()?;
        if matches!(first, b'\r' | b'\n') {
            return None;
        }
        if !first.is_ascii_digit() {
            prefix = Some(first);
            part = rest;
        }
        part
    };
    let value = part
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .fold(0i32, |n, b| {
            n.wrapping_mul(10).wrapping_add(i32::from(b - b'0'))
        });
    Some((prefix, value))
}
