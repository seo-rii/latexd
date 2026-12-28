//! Bibliographies for LaTeX without an external program.
//!
//! [`run`] does what the program BibTeX 0.99d does for one `.aux` file: it reads the
//! citations, the style (`.bst`) and the databases (`.bib`), runs the style and
//! returns the text of the `.bbl` file and the messages of the `.blg` file. The
//! caller supplies all file contents, so this works in a browser as well.
//!
//! This is an independent implementation. It follows the manuals of BibTeX
//! ("BibTeXing" and "Designing BibTeX Styles") and, where they are silent, what the
//! installed program was seen to do with test files. No code of BibTeX is used.
//! `scripts/compare_tex_bibtex.py` compares both programs.
//!
//! After a run of TeX, [`aux_files`] and [`need`] tell what has to be made (again).
//!
//! Differences on purpose: a style that does not end is stopped by [`Limits`], and
//! the messages about table sizes and statistics are missing.

mod auxfile;
mod chars;
mod compile;
mod database;
mod entries;
mod files;
mod heap;
mod machine;
mod names;
mod output;
mod program;
mod report;
mod rerun;
mod source;
mod strings;
mod style;

use std::sync::Arc;

pub use report::{Message, Severity};
pub use rerun::{Need, aux_files, need, uses_biber};

/// The search path that a file belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    Aux,
    Bst,
    Bib,
}

/// Ends runs of broken or hostile files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Operations of the style; long strings count as several.
    pub steps: u64,
    /// Bytes of all strings that exist at one time.
    pub memory: usize,
    /// Bytes of the `.bbl` file, and of the messages.
    pub output: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            steps: 200_000_000,
            memory: 256 << 20,
            output: 64 << 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// An entry that this many others refer to with `crossref` is listed even if it
    /// is not cited.
    pub min_crossrefs: usize,
    pub limits: Limits,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            min_crossrefs: 2,
            limits: Limits::default(),
        }
    }
}

/// One request for a file. Missing files are listed as well, because the result
/// changes when they appear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRecord {
    pub name: String,
    pub kind: FileKind,
    pub data: Option<Arc<[u8]>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The bibliography, or what there was of it when an error ended the run.
    pub bbl: Vec<u8>,
    /// The text of the `.blg` file without statistics.
    pub blg: Vec<u8>,
    pub messages: Vec<Message>,
    /// The worst message, `None` if there was none.
    pub worst: Option<Severity>,
    pub reads: Vec<ReadRecord>,
    /// The work of the style, as in [`Limits::steps`].
    pub steps: u64,
}

impl Output {
    /// The exit status that BibTeX would have.
    pub fn status(&self) -> i32 {
        match self.worst {
            None | Some(Severity::Warning) => 0,
            Some(Severity::Error) => 2,
            Some(Severity::Fatal) => 3,
        }
    }
}

/// Gives the contents of a file, or `None` if there is none. The name has its
/// extension.
pub type Read<'a> = dyn FnMut(&str, FileKind) -> Option<Arc<[u8]>> + 'a;

/// Makes the bibliography for one `.aux` file and those that it includes. The
/// extension `.aux` may be missing in `aux`.
pub fn run(aux: &str, options: &Options, read: &mut Read<'_>) -> Output {
    let mut job = files::Files::new(read);
    let mut report = report::Report::new(options.limits.output);
    let mut bbl = Vec::new();
    let mut steps = 0;
    let result = make(aux, options, &mut job, &mut report, &mut bbl, &mut steps);
    let (blg, messages, worst) = report.finish(result);
    Output {
        bbl,
        blg,
        messages,
        worst,
        reads: job.reads,
        steps,
    }
}

/// Does [`run`] for each file: packages such as `multibib` and `chapterbib` have one
/// bibliography per `.aux` file.
pub fn run_all(aux: &[&str], options: &Options, read: &mut Read<'_>) -> Vec<Output> {
    aux.iter().map(|name| run(name, options, read)).collect()
}

fn make(
    aux: &str,
    options: &Options,
    files: &mut files::Files<'_, '_>,
    report: &mut report::Report,
    bbl: &mut Vec<u8>,
    steps: &mut u64,
) -> Result<(), report::Stop> {
    let citations = auxfile::read(aux, files, report)?;
    match citations.and_then(|citations| style::Runner::new(citations, options, report, bbl)) {
        Some(runner) => runner.run(steps),
        None => Ok(()),
    }
}
