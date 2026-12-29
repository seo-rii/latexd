//! Runs small TeX programs and compares the transcripts with those of pdfTeX and XeTeX.
//!
//! `scripts/compare_tex_engine.py --record tests/programs/NAME.tex` writes the
//! expected transcript with an installed pdfTeX, and with `--program xetex` that of
//! XeTeX for the programs in `tests/programs/xetex`. The programs start without a
//! format and may use the fonts that are bundled in `tex-fonts`. For PDF object
//! comparisons, record the reference with `--record-pdf`.

mod pdf_dump;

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
        let data = match kind {
            FileKind::Tfm => std::fs::read(self.fonts.join("tfm").join(name)).ok()?,
            FileKind::Type1 => std::fs::read(self.fonts.join("type1").join(name)).ok()?,
            FileKind::FontMap if name == "pdftex.map" => b"cmr10 CMR10 <cmr10.pfb\n".to_vec(),
            _ => std::fs::read(self.programs.join(name)).ok()?,
        };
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

fn execute(program: &Path, follows: Program) -> Box<Engine> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let host = Files {
        programs: program.parent().unwrap().into(),
        fonts: manifest.join("../tex-fonts/assets/classic"),
    };
    let config = Config {
        program: follows,
        xdv: true,
        epoch_seconds: 1_000_000_000,
        ..Config::default()
    };
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run(&program.file_name().unwrap().to_string_lossy());
    engine
}

fn run(program: &Path, follows: Program) -> Vec<String> {
    let engine = execute(program, follows);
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
fn font_files_are_reported_in_their_pdftex_order() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let page = manifest.join("tests/programs/pdf/pdf_font.tex");
    let engine = execute(&page, Program::PdfTex);
    let log = String::from_utf8_lossy(&engine.log_file);
    assert!(log.contains("[0{pdftex.map}]"), "{log}");
    assert_eq!(log.matches("<./cmr10.pfb>").count(), 1);
    assert!(log.contains("10 PDF objects out of 1000"), "{log}");

    // This map has no prefix, so the default map is never read. A shared
    // encoding is reported on first use. The first font is embedded in full.
    struct Maps(Files);
    impl Host for Maps {
        fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            let data = match name {
                "custom.map" => {
                    b"cmr7 CMR7 <caps.enc <<cmr7.pfb\ncmr10 CMR10 <caps.enc <cmr10.pfb\n".to_vec()
                }
                "caps.enc" => {
                    let mut names = vec!["/.notdef"; 256];
                    names[32] = "/space";
                    names[65] = "/A";
                    names[66] = "/B";
                    format!("/Caps [{}] def", names.join(" ")).into_bytes()
                }
                _ => return self.0.read(name, kind),
            };
            Some(HostFile {
                path: name.into(),
                data: data.into(),
            })
        }
    }
    let host = Maps(Files {
        programs: manifest.join("tests/programs"),
        fonts: manifest.join("../tex-fonts/assets/classic"),
    });
    let mut engine = Engine::initex(Config::default(), Some(Box::new(host)));
    let input = concat!(
        r"\catcode123=1 \catcode125=2 \pdfoutput=1 \font\a=cmr7 \font\b=cmr10 ",
        r"\pdfmapfile{custom}\pdfspacefont{absent}\shipout\hbox{\a A\b A\pdfinterwordspaceon\kern4pt B}\end"
    );
    let status = engine.run(input);
    let log = String::from_utf8_lossy(&engine.log_file);
    assert_eq!(status, 0, "{log}");
    let log = String::from_utf8_lossy(&engine.term_out).replace('\n', "");
    assert!(!log.contains("{pdftex.map}"), "{log}");
    assert!(log.contains("{custom.map}"), "{log}");
    assert_eq!(log.matches("{caps.enc}").count(), 1, "{log}");
    assert!(log.contains("<./cmr10.pfb><<./cmr7.pfb>>"), "{log}");
    // An encoding with /space at 32 can supply the space itself.
    assert_eq!(engine.pdf.space_font_number, None);
    let page = engine.pdf.pages.get(0).unwrap();
    let codes: Vec<_> = page.chars.iter().map(|glyph| glyph.code).collect();
    assert_eq!(codes, b"AA B");
}

#[test]
fn pdf_objects_equal_those_of_pdftex() {
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&programs).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".pdf.txt") {
            files.push(path.with_extension("").with_extension("tex"));
        }
    }
    // Font transcripts contain installation paths. These programs only have
    // an object comparison, so each of them needs a reference description.
    for entry in std::fs::read_dir(programs.join("pdf")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "tex") {
            files.push(path);
        }
    }
    files.sort();
    assert!(!files.is_empty());
    for program in files {
        let expected = std::fs::read_to_string(program.with_extension("pdf.txt")).unwrap();
        assert!(expected.starts_with("PDF "), "{}", program.display());
        let engine = execute(&program, Program::PdfTex);
        let path = program.with_extension("pdf");
        let name = path.file_name().unwrap().to_str().unwrap();
        let pdf = engine
            .outputs
            .get(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        let got = pdf_dump::describe(pdf);
        let want: Vec<_> = expected.lines().collect();
        for i in 0..want.len().max(got.len()) {
            let pair = (want.get(i), got.get(i));
            if let (Some(one), Some(two)) = pair
                && pdf_dump::same_line(one, two)
            {
                continue;
            }
            panic!(
                "{name}: line {}\n  want {:?}\n  got  {:?}",
                i + 1,
                pair.0,
                pair.1
            );
        }
    }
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
