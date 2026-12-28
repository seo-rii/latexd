//! Runs the crate like the program `bibtex`, for comparison with it.
//!
//! `bibtexrun [--dir DIR] [--min-crossrefs N] [--steps N] NAME[.aux]`
//!
//! Finds styles and databases in DIR and then in the directories of `BSTINPUTS` and
//! `BIBINPUTS`, without their subdirectories. Writes `NAME.bbl` and `NAME.blg` to DIR
//! and prints the messages.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use tex_bibtex::{FileKind, Options, run};

fn main() -> ExitCode {
    let mut options = Options::default();
    let mut dir = PathBuf::from(".");
    let mut name = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_default();
        match arg.as_str() {
            "--dir" => dir = value().into(),
            "--min-crossrefs" => options.min_crossrefs = value().parse().unwrap_or(2),
            "--steps" => options.limits.steps = value().parse().unwrap_or(0),
            _ => name = arg,
        }
    }
    let start = std::time::Instant::now();
    let output = run(&name, &options, &mut |name, kind| find(&dir, name, kind));
    let time = start.elapsed();
    let job = dir.join(name.strip_suffix(".aux").unwrap_or(&name));
    for (extension, data) in [("bbl", &output.bbl), ("blg", &output.blg)] {
        let path = format!("{}.{extension}", job.display());
        if let Err(error) = std::fs::write(&path, data) {
            eprintln!("{path}: {error}");
        }
    }
    let _ = std::io::stdout().write_all(&output.blg);
    let milliseconds = time.as_secs_f64() * 1000.0;
    eprintln!("{} steps in {milliseconds:.1} ms", output.steps);
    ExitCode::from(output.status() as u8)
}

fn find(dir: &Path, name: &str, kind: FileKind) -> Option<Arc<[u8]>> {
    let variable = match kind {
        FileKind::Aux => None,
        FileKind::Bst => std::env::var_os("BSTINPUTS"),
        FileKind::Bib => std::env::var_os("BIBINPUTS"),
    };
    let more = variable.iter().flat_map(std::env::split_paths);
    std::iter::once(dir.to_owned())
        .chain(more)
        .find_map(|dir| std::fs::read(dir.join(name)).ok())
        .map(Arc::from)
}
