//! Runs small TeX programs and compares the transcripts with those of pdfTeX and XeTeX.
//!
//! `scripts/compare_tex_engine.py --record tests/programs/NAME.tex` writes the
//! expected transcript with an installed pdfTeX, and with `--program xetex` that of
//! XeTeX for the programs in `tests/programs/xetex`. The programs start without a
//! format and may use the fonts that are bundled in `tex-fonts`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tex_engine::{Config, Engine, FileKind, Host, HostFile, Program, md5};

struct Files {
    programs: PathBuf,
    fonts: PathBuf,
}

impl Host for Files {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let dir = match kind {
            FileKind::Tfm => &self.fonts,
            _ => &self.programs,
        };
        let data = std::fs::read(dir.join(name)).ok()?;
        Some(HostFile {
            path: name.into(),
            data: data.into(),
        })
    }
}

/// The transcript without the banner, the memory statistics and empty lines.
/// Must agree with `normalized` in `scripts/compare_tex_engine.py`.
fn normalized(log: &[u8]) -> Vec<String> {
    let text: String = log.iter().map(|&byte| char::from(byte)).collect();
    let mut out = Vec::new();
    let mut skipping = false;
    for line in text
        .lines()
        .skip_while(|line| !line.starts_with("**"))
        .skip(1)
    {
        if line.starts_with("Here is how much of") || line == "PDF statistics:" {
            skipping = true;
        } else if skipping && !line.starts_with(' ') {
            skipping = false;
        }
        if !skipping && !line.trim().is_empty() {
            // The size of a PDF file differs.
            let size = line.starts_with("Output written on") && line.contains(".pdf (");
            let end = if size { line.rfind(", ") } else { None };
            let line = end.map_or(line.trim_end().to_owned(), |end| line[..end].to_owned());
            out.push(line);
        }
    }
    out
}

fn run(program: &Path, follows: Program) -> Vec<String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let host = Files {
        programs: program.parent().unwrap().into(),
        fonts: manifest.join("../tex-fonts/assets/classic/tfm"),
    };
    let config = Config {
        program: follows,
        xdv: true,
        epoch_seconds: 1_000_000_000,
        ..Config::default()
    };
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run(&program.file_name().unwrap().to_string_lossy());
    let mut lines = normalized(&engine.log_file);
    let dvi = &engine.ship.dvi;
    let digest = if dvi.is_empty() {
        "none".to_owned()
    } else {
        md5::hex(&md5::md5(dvi)).to_lowercase()
    };
    lines.push(format!("MD5 of the DVI file: {digest}"));
    lines
}

#[test]
fn transcripts_and_dvi_files_equal_those_of_pdftex() {
    compare_all("tests/programs", Program::PdfTex);
}

#[test]
#[cfg(feature = "encodings")]
fn transcripts_and_xdv_files_equal_those_of_xetex() {
    compare_all("tests/programs/xetex", Program::XeTex);
}

fn compare_all(dir: &str, follows: Program) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let mut programs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.with_extension("log").is_file() && path.extension() == Some("tex".as_ref())
        })
        .collect();
    programs.sort();
    assert!(!programs.is_empty());
    // An engine has large tables, so there must not be one for each program at a time.
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get());
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            // Nested expansion needs more than the 2 MB of a test thread.
            let worker = std::thread::Builder::new().stack_size(64 << 20);
            let work = || {
                while let Some(program) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let got = run(program, follows);
                    results.lock().unwrap().push((program, got));
                }
            };
            worker.spawn_scoped(scope, work).unwrap();
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    assert_eq!(results.len(), programs.len());
    let mut report = String::new();
    for (program, got) in results {
        let expected: Arc<[u8]> = std::fs::read(program.with_extension("log")).unwrap().into();
        let expected: Vec<String> = expected
            .split(|&byte| byte == b'\n')
            .map(|line| line.iter().map(|&byte| char::from(byte)).collect())
            .filter(|line: &String| !line.is_empty())
            .collect();
        if got == expected {
            continue;
        }
        let at = got
            .iter()
            .zip(&expected)
            .take_while(|(a, b)| a == b)
            .count();
        report.push_str(&format!(
            "{}: line {}\n  want {:?}\n  got  {:?}\n",
            program.file_name().unwrap().to_string_lossy(),
            at + 1,
            expected.get(at),
            got.get(at)
        ));
    }
    assert!(report.is_empty(), "{report}");
}
