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
        let start_page = start_page(files, options, read)?;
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
    report.print(b"Sorting entries...");
    let mut dots = report::Dots::new(COMPARISONS);
    sort::sort(&mut entries, &mut |a, b| {
        dots.step(report);
        rules.compare(a, b)
    });
    report.print(format!("done ({} comparisons).\n", dots.count()).as_bytes());
    entries
}

fn start_page(
    files: &Files,
    options: &Options,
    read: &mut Read<'_>,
) -> Result<Option<String>, String> {
    let Some(start) = &options.start_page else {
        return Ok(None);
    };
    if let StartPage::Text(text) = start {
        return Ok(Some(text.clone()));
    }
    let input = files.inputs.first().map_or("", String::as_str);
    let name = format!("{}.log", input.strip_suffix(".idx").unwrap_or(input));
    let file =
        read(&name, FileKind::Log).ok_or_else(|| format!("Source log file {name} not found."))?;
    Ok(last_page(&file.data).map(|last| {
        let next = last.wrapping_add(1);
        let next = match start {
            StartPage::Odd if next % 2 == 0 => next + 1,
            StartPage::Even if next % 2 != 0 => next + 1,
            _ => next,
        };
        next.to_string()
    }))
}

/// The last number behind an opening square bracket in a transcript of TeX.
fn last_page(log: &[u8]) -> Option<i32> {
    // What is before the first bracket does not count.
    let start = log.iter().position(|&byte| byte == b'[')?;
    let mut parts = log[start + 1..].rsplit(|&byte| byte == b'[');
    parts.find_map(|part| {
        let part = part.trim_ascii_start();
        let digits = part.iter().take_while(|byte| byte.is_ascii_digit()).count();
        std::str::from_utf8(&part[..digits]).ok()?.parse().ok()
    })
}
