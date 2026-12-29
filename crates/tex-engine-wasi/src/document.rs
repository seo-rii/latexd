//! One document that is typeset again and again while its files change.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tex_engine::session::{Session, SessionOptions};
use tex_engine::{Config, FileKind, HostFile};

use crate::diagnostics::{Diagnostic, Level};
use crate::files::{AfterPage, Project, ProjectHost, inner_name};

const SP_PER_PT: f64 = 65536.0 * 72.27 / 72.0;
/// Runs until the written files must have settled, over all parts of a build.
const MAX_PASSES: usize = 5;
/// Fewer than on a computer: a snapshot of a long document takes 3 MB, and those of
/// two runs exist at the same time.
const MAX_SNAPSHOTS: usize = 96;

/// What the engine needs from the program around it.
pub trait Outside: Send {
    /// Finds a file of the TeX trees. The name is relative and has no `..`.
    fn tex_file(&mut self, name: &str, kind: FileKind) -> Option<HostFile>;

    /// Asked after each page: should the build return, to go on later?
    fn pause(&mut self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub entry: String,
    /// The time that the document sees, in seconds since 1970.
    pub epoch_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageInfo {
    /// The digest of the contents, and a number that tells equal pages apart.
    pub id: String,
    /// Size in PDF points.
    pub width: f64,
    pub height: f64,
    /// The previous build had no page with this id.
    pub new: bool,
}

/// The worker can supply a bibliography for a known biblatex control file.
/// A second pass must ask for the same data before its result is accepted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bibliography {
    pub file: String,
    pub control: String,
    pub supplied: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    /// The build has stopped at a page and goes on with the next call. Nothing else
    /// is filled in then.
    pub paused: bool,
    pub pages: Vec<PageInfo>,
    pub diagnostics: Vec<Diagnostic>,
    /// Runs of the engine, and pages that the first one took over from a snapshot.
    pub passes: usize,
    pub resumed_pages: usize,
    /// False if references still changed in the last run.
    pub settled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub biber: Option<Bibliography>,
}

/// What a page shows of the files of the project.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceMap {
    pub files: Vec<String>,
    /// Index in `files`, first byte, end; then left, top, right and bottom in PDF
    /// points from the upper left corner.
    pub runs: Vec<(usize, u32, u32, f64, f64, f64, f64)>,
}

/// Progress of a build that may pause.
#[derive(Default)]
struct Progress {
    /// [`Project::changes`] when the build began.
    changes: u64,
    passes: usize,
    /// Set by the first run.
    resumed_pages: Option<usize>,
}

pub struct Document {
    session: Session,
    project: Project,
    after_page: AfterPage,
    entry: String,
    progress: Progress,
    /// Page ids of the last finished build and their places.
    pages: HashMap<String, usize>,
}

impl Document {
    pub fn new(
        settings: Settings,
        format: &[u8],
        project: Project,
        outside: Box<dyn Outside>,
    ) -> Result<Self, String> {
        let entry = inner_name(&settings.entry)
            .ok_or_else(|| format!("not a project file name: {}", settings.entry))?;
        let after_page = AfterPage::default();
        let host = ProjectHost {
            project: project.clone(),
            outside,
            after_page: after_page.clone(),
            epoch_seconds: settings.epoch_seconds,
            known: HashMap::new(),
        };
        let config = Config {
            epoch_seconds: settings.epoch_seconds,
            // Messages are shown in a list and not on an old terminal.
            max_print_line: 100_000,
            unattended: true,
            closing_line: r"\end{document}".to_owned(),
            ..Config::default()
        };
        let first_line = match entry.contains(' ') {
            true => format!("\"{entry}\""),
            false => entry.clone(),
        };
        let options = SessionOptions {
            passes: MAX_PASSES,
            snapshots: MAX_SNAPSHOTS,
            ..SessionOptions::default()
        };
        let session = Session::new(config, Some(format), Box::new(host), &first_line, options)?;
        Ok(Self {
            session,
            project,
            after_page,
            entry,
            progress: Progress::default(),
            pages: HashMap::new(),
        })
    }

    /// Typesets the document with the present files, or goes on with a build that has
    /// paused. After a change of the files this is a new build, which starts from the
    /// snapshots of the old one.
    pub fn build(&mut self) -> Report {
        let changes = self.project.changes();
        if self.progress.changes != changes {
            self.progress = Progress {
                changes,
                ..Progress::default()
            };
        }
        // A pause loses the count of the runs, so the last ones do not pause.
        let may_pause = self.progress.passes < MAX_PASSES;
        let after_page = self.after_page.clone();
        let outcome = self.session.run(&mut |_| {
            if may_pause {
                after_page.mark();
            }
        });
        self.progress.passes += outcome.passes.len();
        let reused = outcome.passes.first().map_or(0, |pass| pass.reused_pages);
        self.progress.resumed_pages.get_or_insert(reused);
        if !outcome.cancelled {
            return self.report(outcome.settled);
        }
        self.progress.passes -= 1;
        Report {
            paused: true,
            pages: Vec::new(),
            diagnostics: Vec::new(),
            passes: self.progress.passes,
            resumed_pages: 0,
            settled: false,
            biber: None,
        }
    }

    fn report(&mut self, settled: bool) -> Report {
        let progress = std::mem::take(&mut self.progress);
        Report {
            paused: false,
            pages: self.take_pages(),
            diagnostics: self.diagnostics(),
            passes: progress.passes,
            resumed_pages: progress.resumed_pages.unwrap_or(0),
            settled,
            biber: self.bibliography(),
        }
    }

    fn take_pages(&mut self) -> Vec<PageInfo> {
        let engine = self.session.engine_mut();
        let all: Vec<usize> = (0..engine.pdf.pages.len()).collect();
        let digests = engine.page_digests(&all);
        let bitmaps = self.project.bitmap_tag();
        let mut seen = HashMap::<&str, usize>::new();
        let mut infos = Vec::new();
        for (page, digest) in engine.pdf.pages.iter().zip(&digests) {
            let count = seen.entry(digest).or_default();
            let id = format!("{digest}{bitmaps}-{count}");
            *count += 1;
            let [width, height] = page.size_bp();
            infos.push(PageInfo {
                new: !self.pages.contains_key(&id),
                id,
                width,
                height,
            });
        }
        let ids = infos.iter().map(|page| page.id.clone());
        self.pages = ids.zip(0..).collect();
        infos
    }

    fn bibliography(&self) -> Option<Bibliography> {
        let engine = self.session.engine();
        let job = engine.job_name_text();
        let bytes = engine.outputs.get(&format!("{job}.bcf"))?;
        // Bound the control data copied across the WASI interface. Empty,
        // invalid or oversized requests retain the usual Biber warning.
        if bytes.is_empty() || bytes.len() > 256 * 1024 {
            return None;
        }
        let file = format!("{job}.bbl");
        Some(Bibliography {
            supplied: self.project.contains(&file),
            file,
            control: std::str::from_utf8(bytes).ok()?.to_owned(),
        })
    }

    fn diagnostics(&self) -> Vec<Diagnostic> {
        let messages = self.session.messages(&self.entry).into_iter();
        let mut found: Vec<Diagnostic> = messages.map(Diagnostic::from).collect();
        let bbl = format!("{}.bbl", self.session.engine().job_name_text());
        if self.session.needs_biber() && !self.project.contains(&bbl) {
            found.push(Diagnostic {
                level: Level::Warning,
                file: None,
                line: None,
                message: format!("the browser can not run Biber; add {bbl} to the project"),
            });
        }
        found
    }

    fn page(&self, id: &str) -> Result<usize, String> {
        let index = self.pages.get(id).copied();
        index.ok_or_else(|| format!("the document has no page {id}"))
    }

    /// PDF files with one page each, for pages of the last finished build.
    pub fn page_files(&mut self, ids: &[String]) -> Result<Vec<Vec<u8>>, String> {
        let indices: Result<Vec<usize>, String> = ids.iter().map(|id| self.page(id)).collect();
        let engine = self.session.engine_mut();
        let whole = format!("{}.pdf", engine.job_name_text());
        Ok(engine.single_page_files(&indices?, &whole))
    }

    /// Which part of the project files made which part of a page.
    pub fn source_map(&self, id: &str) -> Result<SourceMap, String> {
        let engine = self.session.engine();
        let page = engine.pdf.pages.get(self.page(id)?);
        let page = page.ok_or("the page is not there any more")?;
        let mut files: Vec<String> = Vec::new();
        let mut runs = Vec::new();
        for run in engine.source_runs(page, &|name| self.project.contains(name)) {
            let known = files.iter().position(|file| **file == *run.file);
            let file = known.unwrap_or_else(|| {
                files.push(run.file.to_string());
                files.len() - 1
            });
            let rect = run.rect;
            let [left, top, right, bottom] =
                [rect.left, rect.top, rect.right, rect.bottom].map(|value| tenths(points(value)));
            runs.push((file, run.start, run.end, left, top, right, bottom));
        }
        Ok(SourceMap { files, runs })
    }

    /// The whole document as a PDF file.
    pub fn pdf(&mut self) -> Result<Vec<u8>, String> {
        let engine = self.session.engine_mut();
        if engine.pdf.pages.is_empty() {
            return Err("the document has no pages".to_owned());
        }
        engine.write_pdf_file();
        let name = format!("{}.pdf", engine.job_name_text());
        let data = engine.outputs.remove(&name);
        data.map(|data| data.to_vec())
            .ok_or_else(|| "the engine did not write a PDF file".to_owned())
    }

    /// The transcript of the last run.
    pub fn log(&self) -> &[u8] {
        &self.session.engine().log_file
    }
}

fn points(scaled: i32) -> f64 {
    f64::from(scaled) / SP_PER_PT
}

fn tenths(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};

    use super::*;
    use crate::diagnostics::Level;
    use tex_engine::{Engine, Host};

    /// Enough of a format for small pages of words. The engine asks for a pause once in
    /// 256 commands, so `\page` executes some more.
    const FORMAT: &str = r"\catcode`\{=1 \catcode`\}=2 \catcode`\#=6
\pdfoutput=1 \pdfhorigin=0pt \pdfvorigin=0pt \hsize=100pt \vsize=50pt
\parindent=0pt \parfillskip=0pt plus 1fil \baselineskip=12pt \topskip=10pt
\pretolerance=10000 \hbadness=10000 \vbadness=10000 \font\f=cmr10 \f
\output={\global\advance\count0 by 1 \shipout\box255 }
\def\page#1{#1\par\vfill\penalty-10000 \count1=600 \spin}
\def\spin{\advance\count1 by -1 \ifnum\count1>0 \expandafter\spin\fi}
\dump
";

    /// Reads fonts and the format source, and may ask for pauses.
    #[derive(Clone, Default)]
    struct Fonts {
        pauses: Arc<AtomicUsize>,
    }

    // A short PK packet for a single row of black pixels in "A".
    fn bitmap(width: u8) -> Vec<u8> {
        let mut data = vec![247, 89, 0];
        data.extend([0; 16]);
        data.extend([224, 9, b'A', 0, 0, 0, width, width, 1, 0, 0, 255, 245]);
        data
    }

    impl Outside for Fonts {
        fn tex_file(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tex-fonts/assets/classic");
            let data = match (name, kind) {
                ("format.tex", _) => FORMAT.as_bytes().to_vec(),
                ("pdftex.map", _) => b"cmr10 CMR10 <cmr10.pfb\n".to_vec(),
                ("cmmi10.300pk", FileKind::Bitmap) => bitmap(2),
                ("cmmi10.600gf", FileKind::Bitmap) => crate::gf::sample(2, 0, &[0, 2]),
                (_, FileKind::Tfm) => std::fs::read(assets.join("tfm").join(name)).ok()?,
                (_, FileKind::Type1) => std::fs::read(assets.join("type1").join(name)).ok()?,
                _ => return None,
            };
            Some(HostFile {
                path: format!("/texmf/{name}").into(),
                data: data.into(),
            })
        }

        fn pause(&mut self) -> bool {
            let left = self.pauses.load(Ordering::Relaxed);
            self.pauses.store(left.saturating_sub(1), Ordering::Relaxed);
            left > 0
        }
    }

    impl Host for Fonts {
        fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
            self.tex_file(name, kind)
        }
    }

    fn format() -> Arc<[u8]> {
        static FORMAT: OnceLock<Arc<[u8]>> = OnceLock::new();
        let made = FORMAT.get_or_init(|| {
            let config = Config {
                ini: true,
                ..Config::default()
            };
            let mut engine = Engine::initex(config, Some(Box::new(Fonts::default())));
            engine.run("format");
            engine.outputs["format.fmt"].clone()
        });
        made.clone()
    }

    fn document(project: &Project, outside: &Fonts) -> Document {
        let settings = Settings {
            entry: "main.tex".into(),
            epoch_seconds: 0,
        };
        Document::new(
            settings,
            &format(),
            project.clone(),
            Box::new(outside.clone()),
        )
        .unwrap()
    }

    fn with_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(test)
            .unwrap()
            .join()
            .unwrap();
    }

    fn pages(words: &[&str]) -> Vec<u8> {
        let pages: String = words
            .iter()
            .map(|word| format!("\\page{{{word}}}\n"))
            .collect();
        format!("{pages}\\end\n").into_bytes()
    }

    #[test]
    fn generated_fonts_follow_source_changes_in_preview_and_export() {
        with_stack(|| {
            let project = Project::default();
            let main = br"\pdfcompresslevel=0 \pdfobjcompresslevel=0
\font\bitmap=cmmi10 \bitmap \page{A}\end";
            project.set("main.tex", main.to_vec()).unwrap();
            let mut document = document(&project, &Fonts::default());
            let mut previous = None;
            for width in [2, 4, 6, 6, 3, 6, 2] {
                match width {
                    2 => project.remove("cmmi10.600gf"),
                    3 => project.set("cmmi10.600pk", bitmap(3)).unwrap(),
                    _ => {
                        project.remove("cmmi10.600pk");
                        project
                            .set("cmmi10.600gf", crate::gf::sample(width, 0, &[0, width]))
                            .unwrap();
                    }
                }
                let report = document.build();
                assert_eq!(report.pages.len(), 1);
                let page = &report.pages[0];
                assert_eq!(page.new, previous != Some(width), "bitmap width {width}");
                previous = Some(width);
                let preview = document.page_files(std::slice::from_ref(&page.id)).unwrap();
                for data in [&preview[0], &document.pdf().unwrap()] {
                    let pdf = String::from_utf8_lossy(data);
                    assert!(pdf.contains("/Subtype /Type3"));
                    assert!(pdf.contains(&format!("BI /W {width} /H 1 /IM true")));
                }
            }
        });
    }

    #[test]
    fn bitmap_fonts_in_the_project_override_the_same_resolution_in_a_tree() {
        with_stack(|| {
            let project = Project::default();
            let main = br"\pdfcompresslevel=0 \pdfobjcompresslevel=0
\font\bitmap=cmmi10 at 5pt \bitmap \page{A}\end";
            project.set("main.tex", main.to_vec()).unwrap();
            project.set("cmmi10.600pk", bitmap(1)).unwrap();
            for width in [2, 4] {
                if width == 4 {
                    project.set("cmmi10.300pk", bitmap(width)).unwrap();
                }
                let mut document = document(&project, &Fonts::default());
                let report = document.build();
                assert_eq!(report.pages.len(), 1);
                let preview = document.page_files(&[report.pages[0].id.clone()]).unwrap();
                for data in [&preview[0], &document.pdf().unwrap()] {
                    let pdf = String::from_utf8_lossy(data);
                    assert!(pdf.contains("/Subtype /Type3"));
                    assert!(pdf.contains(&format!("BI /W {width} /H 1 /IM true")));
                }
            }
        });
    }

    #[test]
    fn an_edit_makes_only_its_page_new() {
        with_stack(|| {
            let project = Project::default();
            let mut document = document(&project, &Fonts::default());
            project
                .set("main.tex", pages(&["one", "two", "three", "two"]))
                .unwrap();
            let first = document.build();
            assert!(first.settled && !first.paused);
            assert_eq!(first.pages.len(), 4);
            assert!(first.pages.iter().all(|page| page.new));
            assert_ne!(
                first.pages[1].id, first.pages[3].id,
                "equal pages differ in their number"
            );
            assert!((first.pages[0].width - 100.0 / 72.27 * 72.0).abs() < 0.01);

            project
                .set("main.tex", pages(&["one", "two", "four", "two"]))
                .unwrap();
            let second = document.build();
            let new: Vec<bool> = second.pages.iter().map(|page| page.new).collect();
            assert_eq!(new, [false, false, true, false]);
            assert_eq!(second.resumed_pages, 2);

            let ids = [second.pages[2].id.clone()];
            let files = document.page_files(&ids).unwrap();
            assert!(files.len() == 1 && files[0].starts_with(b"%PDF-"));
            assert!(document.page_files(&[first.pages[2].id.clone()]).is_err());
            let whole = document.pdf().unwrap();
            assert!(whole.starts_with(b"%PDF-") && whole.len() > files[0].len());
        });
    }

    #[test]
    fn magnification_changes_the_preview_id_size_and_click_targets() {
        with_stack(|| {
            let project = Project::default();
            let mut document = document(&project, &Fonts::default());
            let mut build = |mag| {
                let text = format!("\\mag={mag} \\page{{one}}\\end\n");
                project.set("main.tex", text.into()).unwrap();
                let mut report = document.build();
                assert!(report.settled);
                let info = report.pages.pop().unwrap();
                let map = document.source_map(&info.id).unwrap();
                (info, map.runs[0])
            };
            let (normal, a) = build(1000);
            let (large, b) = build(2000);
            assert!(large.new);
            assert_ne!(large.id, normal.id);
            assert_eq!(large.width, 2.0 * normal.width);
            assert_eq!(large.height, 2.0 * normal.height);
            assert_eq!((a.0, a.1, a.2), (b.0, b.1, b.2));
            for (before, after) in [(a.3, b.3), (a.4, b.4), (a.5, b.5), (a.6, b.6)] {
                assert!((after - before * 2.0).abs() < 0.11);
            }
        });
    }

    #[test]
    fn a_page_knows_its_source() {
        with_stack(|| {
            let project = Project::default();
            let text = "\\page{one}\n\\input part \\end\n";
            project.set("main.tex", text.into()).unwrap();
            project
                .set("part.tex", b"\\page{two words}".to_vec())
                .unwrap();
            let mut document = document(&project, &Fonts::default());
            let report = document.build();
            let map = document.source_map(&report.pages[1].id).unwrap();
            assert_eq!(map.files, ["part.tex"]);
            let (file, start, end, left, top, right, bottom) = map.runs[0];
            assert_eq!((file, start, end), (0, 6, 15));
            assert!(left < right && top < bottom && bottom < 50.0);
            assert!(document.source_map("nothing").is_err());
        });
    }

    #[test]
    fn a_build_that_pauses_gives_the_same_pages() {
        with_stack(|| {
            let words = ["one", "two", "three", "four", "five"];
            let project = Project::default();
            project.set("main.tex", pages(&words)).unwrap();
            let expected = document(&project, &Fonts::default()).build();

            let outside = Fonts::default();
            outside.pauses.store(3, Ordering::Relaxed);
            let mut document = document(&project, &outside);
            let mut parts = 0;
            let report = loop {
                let report = document.build();
                if !report.paused {
                    break report;
                }
                parts += 1;
            };
            assert_eq!(parts, 3);
            assert_eq!(report, expected);
        });
    }

    #[test]
    fn a_file_may_change_while_a_build_is_paused() {
        with_stack(|| {
            let project = Project::default();
            project
                .set("main.tex", pages(&["one", "two", "three"]))
                .unwrap();
            let outside = Fonts::default();
            outside.pauses.store(1, Ordering::Relaxed);
            let mut changed = document(&project, &outside);
            assert!(changed.build().paused);
            project
                .set("main.tex", pages(&["zero", "two", "three"]))
                .unwrap();
            let report = changed.build();
            let clean = document(&project, &Fonts::default()).build();
            assert_eq!(report.pages, clean.pages);
        });
    }

    /// Counts its runs in a file that it reads again.
    const UNSETTLED: &str = r"\newlinechar=-1
\openin1=main.aux \ifeof1 \else\closein1 \input main.aux \fi
\advance\count9 by 1 \immediate\openout1=main.aux
\immediate\write1{\count9=\the\count9\relax}\immediate\closeout1
\page{one}\page{two}\page{three}\end
";

    /// References that never settle must not make a build that pauses endless.
    #[test]
    fn the_number_of_runs_is_limited_over_all_parts() {
        with_stack(|| {
            let project = Project::default();
            project.set("main.tex", UNSETTLED.into()).unwrap();
            let outside = Fonts::default();
            outside.pauses.store(1000, Ordering::Relaxed);
            let mut document = document(&project, &outside);
            let builds = (0..100).position(|_| !document.build().paused);
            assert!(builds.is_some_and(|count| count > 3), "{builds:?}");
        });
    }

    /// Text that changes all the time abandons many builds. The next one must still be
    /// able to pause, or nothing could stop it.
    #[test]
    fn a_build_after_a_change_has_all_its_runs() {
        with_stack(|| {
            let project = Project::default();
            let outside = Fonts::default();
            outside.pauses.store(1000, Ordering::Relaxed);
            let mut document = document(&project, &outside);
            for edit in 0..4 {
                let text = UNSETTLED.replace("three", &"x".repeat(edit + 1));
                project.set("main.tex", text.into()).unwrap();
                // The pages of three runs.
                for part in 0..9 {
                    assert!(document.build().paused, "edit {edit}, part {part}");
                }
            }
        });
    }

    #[test]
    fn errors_and_missing_files_are_reported() {
        with_stack(|| {
            let project = Project::default();
            project
                .set("main.tex", b"\\page{one}\n\\wrong\n\\end\n".to_vec())
                .unwrap();
            let mut document = document(&project, &Fonts::default());
            let report = document.build();
            assert_eq!(report.pages.len(), 1);
            let error = &report.diagnostics[0];
            assert_eq!(error.message, "Undefined control sequence: \\wrong");
            assert_eq!((error.level, error.line), (Level::Error, Some(2)));
            assert_eq!(error.file.as_deref(), Some("main.tex"));

            project.remove("main.tex");
            let report = document.build();
            assert!(report.pages.is_empty());
            assert!(!report.diagnostics.is_empty());
            assert!(document.pdf().is_err());
        });
    }

    #[test]
    fn an_unfinished_document_keeps_its_pages() {
        with_stack(|| {
            let project = Project::default();
            let text = b"\\input missing \\page{one}\\page{two}\n".to_vec();
            project.set("main.tex", text).unwrap();
            // The format of the test has no environments: `\end` ends the job.
            let report = document(&project, &Fonts::default()).build();
            assert_eq!(report.pages.len(), 2);
            let messages = report.diagnostics.iter().map(|item| item.message.as_str());
            assert_eq!(
                messages.collect::<Vec<_>>(),
                ["I can't find file `missing'", "The main file has no end"]
            );
        });
    }

    #[test]
    fn a_combined_index_can_be_requested_in_memory() {
        with_stack(|| {
            let project = Project::default();
            let text = r#"\immediate\openout1=a.idx
\immediate\write1{\string\indexentry{record}{1}}
\immediate\closeout1
\immediate\openout1=b.idx
\immediate\write1{\string\indexentry{record}{9}}
\immediate\closeout1
\immediate\write18{makeindex -o "all.ind" a.idx b.idx}
\page{one}
\begingroup
\def\begin#1{}\def\end#1{}\def\item{}
\openin1=all.ind \ifeof1 \else \closein1 \input all.ind \fi
\endgroup\end"#;
            project.set("main.tex", text.into()).unwrap();
            let mut edited = document(&project, &Fonts::default());
            let first = edited.build();
            assert_eq!(first.diagnostics, []);
            assert_eq!(first.pages.len(), 2);
            project
                .set("main.tex", text.replace("{9}", "{8}").into())
                .unwrap();
            let second = edited.build();
            assert!(second.settled);
            assert_eq!(second.diagnostics, []);
            assert_eq!(first.pages[0].id, second.pages[0].id);
            assert_ne!(first.pages[1].id, second.pages[1].id);
            let clean = document(&project, &Fonts::default()).build();
            assert_eq!(second.pages.len(), clean.pages.len());
            for (changed, fresh) in second.pages.iter().zip(&clean.pages) {
                assert_eq!(changed.id, fresh.id);
            }
        });
    }

    #[test]
    fn an_index_uses_the_project_style_and_updates_the_preview() {
        with_stack(|| {
            let project = Project::default();
            let text = r"\immediate\openout1=main.idx
\immediate\write1{\string\indexentry{record}{1}}
\immediate\closeout1
\immediate\write18{makeindex -s custom.ist main.idx}
\page{one}
\begingroup
\def\begin#1{}\def\end#1{}\def\item{}
\openin1=main.ind \ifeof1 \else \closein1 \input main.ind \fi
\endgroup\end";
            project.set("main.tex", text.into()).unwrap();
            let mut edited = document(&project, &Fonts::default());
            let missing = edited.build();
            assert!(
                missing
                    .diagnostics
                    .iter()
                    .any(|d| d.message.starts_with("MakeIndex: ")
                        && d.message.contains("custom.ist"))
            );
            assert_eq!(missing.pages.len(), 1);
            project
                .set("custom.ist", b"delim_0 \" and \"\n".to_vec())
                .unwrap();
            let first = edited.build();
            assert_eq!(first.diagnostics, []);
            assert_eq!(first.pages.len(), 2);
            project
                .set("custom.ist", b"delim_0 \" on \"\n".to_vec())
                .unwrap();
            let second = edited.build();
            assert!(second.settled);
            assert_eq!(second.diagnostics, []);
            assert_eq!(first.pages[0].id, second.pages[0].id);
            assert_ne!(first.pages[1].id, second.pages[1].id);
            assert!(!second.pages[0].new && second.pages[1].new);
            let clean = document(&project, &Fonts::default()).build();
            assert_eq!(second.pages.len(), clean.pages.len());
            for (changed, fresh) in second.pages.iter().zip(&clean.pages) {
                assert_eq!(changed.id, fresh.id);
            }
        });
    }

    #[test]
    fn a_document_for_biber_needs_a_finished_bibliography() {
        with_stack(|| {
            let project = Project::default();
            let text = "\\immediate\\openout1=main.bcf \\immediate\\closeout1 \\page{one}\\end\n";
            project.set("main.tex", text.into()).unwrap();
            let mut document = document(&project, &Fonts::default());
            let report = document.build();
            assert_eq!(report.diagnostics.len(), 1);
            let expected = "the browser can not run Biber; add main.bbl to the project";
            assert_eq!(report.diagnostics[0].message, expected);
            assert!(report.biber.is_none());
            let text = "\\immediate\\openout1=main.bcf \\immediate\\write1{control}\\immediate\\closeout1 \\page{two}\\end\n";
            project.set("main.tex", text.into()).unwrap();
            let request = document.build().biber.unwrap();
            assert_eq!(request.file, "main.bbl");
            assert_eq!(request.control, "control\n");
            assert!(!request.supplied);
            project.set("main.bbl", Vec::new()).unwrap();
            let supplied = document.build();
            assert_eq!(supplied.diagnostics, []);
            assert!(supplied.biber.unwrap().supplied);
        });
    }

    #[test]
    fn a_wrong_entry_or_format_is_an_error() {
        let open = |entry: &str, format: &[u8]| {
            let settings = Settings {
                entry: entry.into(),
                epoch_seconds: 0,
            };
            Document::new(
                settings,
                format,
                Project::default(),
                Box::new(Fonts::default()),
            )
            .err()
        };
        assert!(open("../main.tex", b"").unwrap().contains("../main.tex"));
        assert!(open("main.tex", b"not a format").is_some());
    }
}
