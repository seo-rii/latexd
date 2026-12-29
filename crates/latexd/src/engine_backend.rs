//! Compiles with the TeX-compatible engine (`--compiler-bin engine`).
//!
//! The engine and its snapshots live on a thread of their own, because TeX needs
//! a large native stack. One thread serves one document for as long as the daemon
//! runs. Pages that an edit does not change keep their identity and their file.
//! With the `xelatex` feature, a leading `% !TEX program = xelatex` (or `xetex`)
//! on the main file selects XeLaTeX. Other documents still use pdfLaTeX.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use hmr_protocol::{Diagnostic, DiagnosticLevel, PageAnchors, PagePreviewArtifact};
use tex_engine::{
    Config, Engine, FileKind, Program,
    md5::md5,
    messages::Level,
    session::{Session, SessionOptions},
    texmf::{NativeHost, ProjectRoot, Texmf},
};

use crate::{
    compiler::{ArtifactSourceSpan, ArtifactSyncSpan, PageArtifactMeta, PageSyncMapArtifact},
    page_anchors::{EnginePage, collect_engine},
    pdf_export::write_recipe,
    viewer_prefixed_path,
};

/// The value of `--compiler-bin` that selects this backend.
pub(crate) const NAME: &str = "engine";

const STACK_BYTES: usize = 256 << 20;
const SP_PER_PT: f64 = 65536.0 * 72.27 / 72.0;
const BIBER_TIMEOUT: Duration = Duration::from_secs(60);
/// The first run and one after each run of Biber.
const MAX_BIBER_ROUNDS: usize = 3;

pub(crate) struct Job {
    /// Directory with the captured inputs.
    pub root: Utf8PathBuf,
    pub toplevel: Utf8PathBuf,
    pub rev: u64,
    pub build_root: Utf8PathBuf,
    /// Texts of the project files, for navigation hints.
    pub sources: BTreeMap<Utf8PathBuf, String>,
    /// Answer when the pages are there, and write the file of the whole document then.
    /// See [`finish_writing`].
    pub pages_first: bool,
}

impl Job {
    #[cfg(not(feature = "xelatex"))]
    fn program(&self) -> Program {
        Program::PdfTex
    }

    #[cfg(feature = "xelatex")]
    fn program(&self) -> Program {
        if let Some(source) = self.sources.get(&self.toplevel) {
            return header_program(source);
        }
        // Exports without navigation hints have only the captured files.
        if let Some(path) = inner_path(self.toplevel.as_str())
            && let Ok(source) = fs::read(self.root.join(path))
        {
            return header_program(&String::from_utf8_lossy(&source));
        }
        Program::PdfTex
    }
}

/// Only the first program directive in the opening comments counts. Its
/// value selects a built-in profile and is never used as a command line.
#[cfg(feature = "xelatex")]
fn header_program(source: &str) -> Program {
    for line in source.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(comment) = line.strip_prefix('%') else {
            break;
        };
        let Some((key, value)) = comment.split_once('=') else {
            continue;
        };
        let mut key = key.split_ascii_whitespace();
        if key.next().is_some_and(|s| s.eq_ignore_ascii_case("!tex"))
            && key
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("program"))
            && key.next().is_none()
        {
            let value = value.trim();
            if value.eq_ignore_ascii_case("xelatex") || value.eq_ignore_ascii_case("xetex") {
                return Program::XeTex;
            }
            break;
        }
    }
    Program::PdfTex
}

#[derive(Debug, Default)]
pub(crate) struct Build {
    pub pdf_path: Utf8PathBuf,
    pub diagnostics: Vec<Diagnostic>,
    /// Files of the project that the document has read.
    pub inputs: Vec<Utf8PathBuf>,
    pub pages: Vec<PageArtifactMeta>,
    pub artifacts: Vec<PagePreviewArtifact>,
    pub anchors: BTreeMap<String, PageAnchors>,
    pub passes: usize,
    /// The auxiliary files did not change any more in the last pass.
    pub settled: bool,
    /// Pages that the first pass took over from a snapshot.
    pub resumed_pages: usize,
    /// Passes that did not start from the beginning.
    pub resumed_passes: usize,
    /// Pages at the end that the last pass took over from the last complete run.
    pub kept_pages: usize,
    /// Why it did not, if it compared a page with that run.
    pub tail_mismatch: Option<&'static str>,
    /// Pages whose file was not written again.
    pub reused_pages: usize,
    pub external_processes: usize,
    pub phases: Vec<(&'static str, Duration)>,
}

/// Files of whole documents that an engine thread has announced and not written yet.
static ANNOUNCED: Mutex<BTreeSet<Utf8PathBuf>> = Mutex::new(BTreeSet::new());

struct Announced(Utf8PathBuf);

impl Announced {
    fn new(path: &Utf8Path) -> Self {
        let mut announced = ANNOUNCED.lock().unwrap_or_else(PoisonError::into_inner);
        announced.insert(path.to_owned());
        Self(path.to_owned())
    }
}

impl Drop for Announced {
    fn drop(&mut self) {
        let mut announced = ANNOUNCED.lock().unwrap_or_else(PoisonError::into_inner);
        announced.remove(&self.0);
    }
}

/// Waits for the file of a whole document if an engine thread is about to write it.
pub(crate) async fn finish_writing(path: &Utf8Path) {
    let is_announced = || {
        let announced = ANNOUNCED.lock().unwrap_or_else(PoisonError::into_inner);
        announced.contains(path)
    };
    while is_announced() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// No build if the owner of the stop flag has ended the run.
type Reply = tokio::sync::oneshot::Sender<Result<Option<Build>>>;

/// The engine thread of one document. Dropping it ends the thread.
pub(crate) struct EngineBackend {
    toplevel: Utf8PathBuf,
    stop: Arc<AtomicBool>,
    jobs: mpsc::Sender<(Job, Reply)>,
}

impl EngineBackend {
    fn start(toplevel: Utf8PathBuf, stop: Arc<AtomicBool>) -> Result<Self> {
        let (jobs, received) = mpsc::channel::<(Job, Reply)>();
        let (name, stop_run) = (toplevel.clone(), stop.clone());
        std::thread::Builder::new()
            .name("tex-engine".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let mut worker = None;
                for (job, reply) in received {
                    let mut result = run_job(&mut worker, &name, &stop_run, &job);
                    let mut later = None;
                    if let (Ok(Some(build)), Some(worker)) = (&mut result, &mut worker) {
                        // Without the engine the file can be made from the pages.
                        if job.pages_first
                            && write_recipe(&job.build_root, job.rev, &build.pdf_path, &build.pages)
                                .is_ok()
                        {
                            later = Some(Announced::new(&build.pdf_path));
                        } else if let Err(error) = worker.write_pdf(build) {
                            result = Err(error);
                        }
                    }
                    if result.is_err() {
                        worker = None;
                    }
                    let _ = reply.send(result);
                    if let (Some(Announced(path)), Some(worker)) = (&later, &mut worker)
                        && let Err(error) = worker.write_pdf_file(path)
                    {
                        tracing::warn!(%error, %path, "the whole document was not written");
                    }
                }
            })
            .context("failed to start the engine thread")?;
        Ok(Self {
            toplevel,
            stop,
            jobs,
        })
    }

    /// The thread that is in `slot`, or a new one if it serves another document.
    /// A run ends soon after `stop` becomes true, and the thread stays usable.
    pub fn for_document<'a>(
        slot: &'a mut Option<Self>,
        toplevel: &Utf8Path,
        stop: &Arc<AtomicBool>,
    ) -> Result<&'a mut Self> {
        if slot.as_ref().is_none_or(|old| old.toplevel != toplevel) {
            *slot = Some(Self::start(toplevel.to_owned(), stop.clone())?);
        }
        slot.as_mut().context("the engine thread is missing")
    }

    /// Returns no build if it was stopped from outside.
    pub async fn build(&mut self, job: Job, time_limit: Duration) -> Result<Option<Build>> {
        let (reply, mut result) = tokio::sync::oneshot::channel();
        if self.jobs.send((job, reply)).is_err() {
            bail!("the engine thread has ended");
        }
        let ended = tokio::time::timeout(time_limit, &mut result).await;
        let Ok(result) = ended else {
            self.stop.store(true, Ordering::Relaxed);
            // The thread needs the flag until it has seen it.
            let _ = result.await;
            self.stop.store(false, Ordering::Relaxed);
            bail!(
                "the document did not end within {} seconds; look for a macro or a loop without an end",
                time_limit.as_secs()
            );
        };
        result.context("the engine stopped unexpectedly")?
    }
}

struct Worker {
    session: Session,
    root: ProjectRoot,
    /// Page files of the last build, by page id.
    files: HashMap<String, Utf8PathBuf>,
    /// What the last run of Biber has read.
    biber_input: Option<[u8; 16]>,
}

fn run_job(
    slot: &mut Option<Worker>,
    toplevel: &Utf8Path,
    stop: &Arc<AtomicBool>,
    job: &Job,
) -> Result<Option<Build>> {
    let mut clock = Clock::new();
    let program = job.program();
    if slot
        .as_ref()
        .is_none_or(|worker| worker.session.engine().config.program != program)
    {
        // A switch invalidates every snapshot, auxiliary file and page.
        *slot = None;
        let texmf = Texmf::discover();
        #[cfg(feature = "xelatex")]
        let texmf = if program == Program::XeTex {
            texmf.with_system_fonts()
        } else {
            texmf
        };
        let texmf = Arc::new(texmf);
        if texmf.is_empty() {
            bail!("no TeX tree found; install TeX Live or set TEXMFROOTS");
        }
        let root = ProjectRoot::new(job.root.as_std_path());
        let session = latex_session(&texmf, program, cache_dir().as_deref(), |format| {
            let host = NativeHost::with_root(root.clone(), texmf.clone()).with_stop(stop.clone());
            let session = Session::new(
                config(program),
                Some(format),
                Box::new(host),
                toplevel.as_str(),
                SessionOptions::default(),
            )
            .map_err(anyhow::Error::msg)?;
            // Loaded formats carry their own program, overriding the config.
            if session.engine().config.program != program {
                bail!("the LaTeX format belongs to another engine");
            }
            Ok(session)
        })?;
        *slot = Some(Worker {
            session,
            root,
            files: HashMap::new(),
            biber_input: None,
        });
        clock.phase("engine_start");
    }
    let worker = slot.as_mut().context("the engine was not started")?;
    worker.root.set(job.root.as_std_path());
    worker.build(job, clock)
}

fn config(program: Program) -> Config {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    Config {
        program,
        epoch_seconds: now.map_or(0, |time| time.as_secs() as i64),
        // Messages are shown in an editor and not on an old terminal.
        max_print_line: 100_000,
        unattended: true,
        closing_line: r"\end{document}".to_owned(),
        ..Config::default()
    }
}

struct Clock {
    last: Instant,
    phases: Vec<(&'static str, Duration)>,
}

impl Clock {
    fn new() -> Self {
        Self {
            last: Instant::now(),
            phases: Vec::new(),
        }
    }

    fn phase(&mut self, name: &'static str) {
        let now = Instant::now();
        self.phases.push((name, now - self.last));
        self.last = now;
    }
}

impl Worker {
    fn build(&mut self, job: &Job, mut clock: Clock) -> Result<Option<Build>> {
        let mut build = Build::default();
        let rev_dir = job.build_root.join(format!("rev-{}", job.rev));
        fs::create_dir_all(rev_dir.join("pages"))?;
        for round in 0..MAX_BIBER_ROUNDS {
            let outcome = self.session.run(&mut |_| {});
            if outcome.cancelled {
                return Ok(None);
            }
            build.passes += outcome.passes.len();
            build.resumed_passes += outcome.passes.iter().filter(|pass| pass.resumed).count();
            if let Some(last) = outcome.passes.last() {
                build.kept_pages = last.kept_pages;
                build.tail_mismatch = last.mismatch.filter(|_| last.kept_pages == 0);
            }
            build.settled = outcome.settled;
            if round == 0 {
                build.resumed_pages = outcome.passes.first().map_or(0, |pass| pass.reused_pages);
            }
            clock.phase("engine_run");
            self.write_outputs(&rev_dir)?;
            let ran = self.run_biber(job, &rev_dir, &mut build)?;
            clock.phase("biber");
            if !ran {
                break;
            }
        }
        self.collect_diagnostics(&job.toplevel, &mut build);
        self.collect_inputs(&job.toplevel, &mut build);
        let pages = self.session.engine().pdf.pages.len();
        if pages == 0 {
            bail!(match build.diagnostics.first() {
                Some(first) => format!("the document has no pages: {}", first.message),
                None => "the document has no pages".to_owned(),
            });
        }
        self.write_pages(job, &mut build)?;
        clock.phase("page_files");
        self.write_source_map(job, &rev_dir, &mut build)?;
        clock.phase("source_map");
        let stem = job.toplevel.file_stem().unwrap_or("main");
        build.pdf_path = rev_dir.join(format!("{stem}.pdf"));
        build.phases = clock.phases;
        Ok(Some(build))
    }

    fn write_pdf(&mut self, build: &mut Build) -> Result<()> {
        let mut clock = Clock::new();
        self.write_pdf_file(&build.pdf_path)?;
        clock.phase("full_pdf");
        build.phases.append(&mut clock.phases);
        Ok(())
    }

    /// Writes the pages of the last run to a file, with the links between them.
    fn write_pdf_file(&mut self, path: &Utf8Path) -> Result<()> {
        let engine = self.session.engine_mut();
        engine.write_pdf_file();
        let name = format!("{}.pdf", engine.job_name_text());
        let data = engine
            .outputs
            .remove(&name)
            .context("the engine did not write a PDF file")?;
        replace_file(path, &data)?;
        Ok(())
    }

    /// Writes the files of the run, for Biber and for a look at them.
    fn write_outputs(&self, rev_dir: &Utf8Path) -> Result<()> {
        let engine = self.session.engine();
        let job = engine.job_name_text();
        fs::write(rev_dir.join(format!("{job}.log")), &engine.log_file)?;
        for (name, data) in &engine.outputs {
            let Some(path) = inner_path(name) else {
                continue;
            };
            let path = rev_dir.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, data)?;
        }
        Ok(())
    }

    /// Runs Biber if its request or the databases have changed. True if the document
    /// must be typeset again. The session itself does the work of BibTeX.
    fn run_biber(&mut self, job: &Job, rev_dir: &Utf8Path, build: &mut Build) -> Result<bool> {
        if !self.session.needs_biber() {
            return Ok(false);
        }
        let engine = self.session.engine();
        let stem = engine.job_name_text();
        let request = engine.outputs.get(&format!("{stem}.bcf"));
        let mut state = request.map_or_else(Vec::new, |data| data.to_vec());
        for (name, data) in databases(&job.root)? {
            state.extend_from_slice(name.as_str().as_bytes());
            state.extend_from_slice(&md5(&data));
            build.inputs.push(name);
        }
        let state = md5(&state);
        if self.biber_input == Some(state) {
            return Ok(false);
        }
        let Ok(path) = which::which("biber") else {
            // The document may bring its own `.bbl` file.
            build.diagnostics.push(Diagnostic {
                level: DiagnosticLevel::Warning,
                file: None,
                line: None,
                message: "Biber is not installed; the bibliography was not updated".into(),
            });
            return Ok(false);
        };
        self.biber_input = Some(state);
        build.external_processes += 1;
        run_program(&path, &stem, &job.root, rev_dir)?;
        let output = rev_dir.join(format!("{stem}.bbl"));
        let Ok(data) = fs::read(&output) else {
            return Ok(false);
        };
        self.session.provide(&format!("{stem}.bbl"), data.into());
        Ok(true)
    }

    fn collect_diagnostics(&self, toplevel: &Utf8Path, build: &mut Build) {
        for message in self.session.messages(toplevel.as_str()) {
            build.diagnostics.push(Diagnostic {
                level: match message.level {
                    Level::Error => DiagnosticLevel::Error,
                    Level::Warning => DiagnosticLevel::Warning,
                },
                file: message.file,
                line: message.line,
                message: message.text,
            });
        }
    }

    fn collect_inputs(&self, toplevel: &Utf8Path, build: &mut Build) {
        let mut inputs: BTreeSet<Utf8PathBuf> = build.inputs.drain(..).collect();
        inputs.insert(toplevel.to_owned());
        let read = self.session.engine().reads.iter();
        let read = read.map(|record| (&*record.name, record.kind, record.data.is_some()));
        for (name, kind, exists) in read
            .chain(self.session.bibliography_sources())
            .chain(self.session.index_sources())
        {
            // A file that is missing now may appear later.
            if !name.starts_with('/')
                && let Some(path) = inner_path(name)
                && (exists || matches!(kind, FileKind::Tex | FileKind::Bib | FileKind::IndexStyle))
            {
                inputs.insert(path);
            }
        }
        build.inputs = inputs.into_iter().collect();
    }

    fn write_pages(&mut self, job: &Job, build: &mut Build) -> Result<()> {
        let engine = self.session.engine_mut();
        let all: Vec<usize> = (0..engine.pdf.pages.len()).collect();
        let digests = engine.page_digests(&all);
        let prefix = latex_profile(engine.config.program)?.page_prefix;
        let mut occurrences = HashMap::<&str, usize>::new();
        let ids: Vec<String> = digests
            .iter()
            .map(|digest| {
                let occurrence = occurrences.entry(digest).or_default();
                *occurrence += 1;
                format!("{prefix}-{digest}-{}", *occurrence - 1)
            })
            .collect();
        let relative = |id: &str| Utf8PathBuf::from(format!("rev-{}/pages/{id}.pdf", job.rev));
        let mut missing = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            // Old revisions are deleted, so each one has all of its files.
            let kept = self.files.get(id).is_some_and(|old| {
                let (old, new) = (job.build_root.join(old), job.build_root.join(relative(id)));
                old == new || fs::hard_link(&old, &new).is_ok() || fs::copy(&old, &new).is_ok()
            });
            if !kept {
                missing.push(index);
            }
        }
        build.reused_pages = ids.len() - missing.len();
        let stem = job.toplevel.file_stem().unwrap_or("main");
        let whole_file = format!("../{stem}.pdf");
        for (index, data) in missing
            .iter()
            .zip(engine.single_page_files(&missing, &whole_file))
        {
            fs::write(job.build_root.join(relative(&ids[*index])), data)?;
        }
        self.files.clear();
        for (index, (id, digest)) in ids.into_iter().zip(digests).enumerate() {
            let page = engine.pdf.pages.get(index).context("a page is missing")?;
            let size = page.size_bp();
            let path = relative(&id);
            build.artifacts.push(PagePreviewArtifact {
                page_id: id.clone(),
                pdf_url: viewer_prefixed_path(&format!(
                    "/artifacts/rev/{}/pages/{id}.pdf",
                    job.rev
                )),
                svg_url: None,
            });
            build.pages.push(PageArtifactMeta {
                page_id: id.clone(),
                index,
                line_count: 0,
                width_pt: size[0].round().max(1.0) as u32,
                height_pt: size[1].round().max(1.0) as u32,
                natural_size_pt: Some(size),
                content_hash: digest,
                text_start_utf8: 0,
                text_end_utf8: 0,
                pdf_artifact_path: path.clone(),
                source_spans: Vec::new(),
            });
            self.files.insert(id, path);
        }
        Ok(())
    }

    fn write_source_map(&self, job: &Job, rev_dir: &Utf8Path, build: &mut Build) -> Result<()> {
        let engine = self.session.engine();
        let wanted = |name: &str| job.sources.contains_key(Utf8Path::new(name));
        let mut map = Vec::new();
        let mut anchors = Vec::new();
        for (page, meta) in engine.pdf.pages.iter().zip(&mut build.pages) {
            let to_pt = |value: i32| (f64::from(value) / SP_PER_PT).max(0.0);
            let runs = engine.source_runs(page, &wanted);
            let mut spans = BTreeMap::<&str, (u32, u32)>::new();
            for run in &runs {
                let span = spans.entry(&run.file).or_insert((run.start, run.end));
                *span = (span.0.min(run.start), span.1.max(run.end));
            }
            meta.source_spans = spans
                .into_iter()
                .map(|(file, (start_utf8, end_utf8))| ArtifactSourceSpan {
                    file: file.into(),
                    start_utf8,
                    end_utf8,
                })
                .collect();
            anchors.push(EnginePage {
                page_id: meta.page_id.clone(),
                destinations: page
                    .dests
                    .iter()
                    .map(|dest| format!("{:?}", dest.id).into_bytes())
                    .collect(),
                sources: runs
                    .iter()
                    .map(|run| (Utf8PathBuf::from(&*run.file), run.start as usize))
                    .collect(),
            });
            map.push(PageSyncMapArtifact {
                page_id: meta.page_id.clone(),
                index: meta.index,
                width_pt: meta.width_pt,
                height_pt: meta.height_pt,
                items: runs
                    .iter()
                    .map(|run| ArtifactSyncSpan {
                        file: Utf8PathBuf::from(&*run.file),
                        start_utf8: run.start,
                        end_utf8: run.end,
                        output_start_utf8: 0,
                        output_end_utf8: 0,
                        left_px: to_pt(run.rect.left).floor() as u32,
                        right_px: to_pt(run.rect.right).ceil() as u32,
                        top_px: to_pt(run.rect.top).floor() as u32,
                        bottom_px: to_pt(run.rect.bottom).ceil() as u32,
                    })
                    .collect(),
            });
        }
        fs::write(rev_dir.join("page-syncmap.json"), serde_json::to_vec(&map)?)?;
        build.anchors = collect_engine(&anchors, &job.sources);
        Ok(())
    }
}

/// A name that stays inside the directory it is relative to.
fn inner_path(name: &str) -> Option<Utf8PathBuf> {
    let mut path = Utf8PathBuf::new();
    for part in Utf8Path::new(name).components() {
        match part {
            camino::Utf8Component::Normal(part) => path.push(part),
            camino::Utf8Component::CurDir => {}
            _ => return None,
        }
    }
    (!path.as_str().is_empty()).then_some(path)
}

/// The `.bib` files of the project.
fn databases(root: &Utf8Path) -> Result<Vec<(Utf8PathBuf, Vec<u8>)>> {
    let mut found = Vec::new();
    let mut waiting = vec![root.to_owned()];
    while let Some(dir) = waiting.pop() {
        for entry in dir.read_dir_utf8()? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                waiting.push(path.to_owned());
            } else if path.extension() == Some("bib") {
                found.push((path.strip_prefix(root)?.to_owned(), fs::read(path)?));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn run_program(
    program: &std::path::Path,
    stem: &str,
    root: &Utf8Path,
    dir: &Utf8Path,
) -> Result<()> {
    let mut command = Command::new(program);
    command
        .arg(stem)
        .current_dir(dir)
        .env("BIBINPUTS", format!(".:{root}:"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to start {}", program.display()))?;
    let start = Instant::now();
    // The exit status says little: a missing entry makes it fail too.
    while child.try_wait()?.is_none() {
        if start.elapsed() > BIBER_TIMEOUT {
            child.kill()?;
            child.wait()?;
            bail!("{} did not finish in time", program.display());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

struct LatexProfile {
    format: &'static str,
    page_prefix: &'static str,
}

// Cargo may enable other engine profiles through a different workspace member.
// A profile needs a working LaTeX format before the daemon can serve it.
fn latex_profile(program: Program) -> Result<LatexProfile> {
    if program == Program::PdfTex {
        Ok(LatexProfile {
            format: "pdflatex",
            page_prefix: "engine",
        })
    } else if program == Program::XeTex {
        Ok(LatexProfile {
            format: "xelatex",
            page_prefix: "engine-xelatex",
        })
    } else {
        bail!("no daemon LaTeX format for {program:?}")
    }
}

/// Load the format for this program, rebuilding it when its inputs change
/// or the engine can no longer read the cached snapshot.
fn latex_session(
    texmf: &Arc<Texmf>,
    program: Program,
    cache: Option<&Utf8Path>,
    open: impl Fn(&[u8]) -> Result<Session>,
) -> Result<Session> {
    let profile = latex_profile(program)?.format;
    let ini = format!("{profile}.ini");
    let name = format!("{profile}-{}", Engine::format_key());
    if let Some(cache) = cache
        && let Some(path) = texmf.find(&ini, FileKind::Tex)
        && let Ok(inputs) = fs::read_to_string(cache.join(format!("{name}.inputs")))
        && inputs.lines().any(|line| {
            line.split_once(' ')
                .is_some_and(|(_, input)| std::path::Path::new(input) == path)
        })
        && inputs.lines().all(|line| match line.split_once(' ') {
            Some((stamp, path)) => stamp == file_stamp(path),
            None => false,
        })
        && let Ok(format) = fs::read(cache.join(format!("{name}.fmt")))
        && let Ok(session) = open(&format)
    {
        return Ok(session);
    }
    let directory = tempfile::tempdir()?;
    let host = NativeHost::new(directory.path(), texmf.clone());
    let config = Config {
        ini: true,
        ..config(program)
    };
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run(&ini);
    let format = engine.outputs.get(&format!("{profile}.fmt")).cloned();
    let Some(format) = format else {
        let error = engine.errors.first().map(|error| error.message.as_str());
        bail!(
            "failed to make the LaTeX format with {ini}: {}",
            error.unwrap_or("no format file was produced")
        );
    };
    if let Some(cache) = cache {
        let mut inputs = String::new();
        for record in &engine.reads {
            if record.data.is_some()
                && let Some(path) = texmf.find(&record.name, record.kind)
            {
                let path = path.to_string_lossy();
                inputs.push_str(&format!("{} {path}\n", file_stamp(&path)));
            }
        }
        // Without a cache the next start takes longer, and that is all.
        let stored = fs::create_dir_all(cache)
            .and_then(|()| replace_file(&cache.join(format!("{name}.fmt")), &format))
            .and_then(|()| replace_file(&cache.join(format!("{name}.inputs")), inputs.as_bytes()));
        if let Err(error) = stored {
            tracing::warn!(%error, %cache, "the LaTeX format was not stored");
        }
    }
    drop(engine);
    open(&format)
}

fn cache_dir() -> Option<Utf8PathBuf> {
    let dir = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|dir| dir.starts_with('/'))
        .or_else(|| Some(format!("{}/.cache", std::env::var("HOME").ok()?)))?;
    Some(Utf8PathBuf::from(dir).join("latexd"))
}

/// Length and time of a file.
fn file_stamp(path: &str) -> String {
    let Ok(meta) = fs::metadata(path) else {
        return "missing".into();
    };
    let time = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    format!("{}-{}", meta.len(), time.map_or(0, |time| time.as_millis()))
}

/// Two daemons may write the same file at the same time.
fn replace_file(path: &Utf8Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Utf8Path::new(".")))?;
    temporary.write_all(data)?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latex_formats_keep_their_page_namespaces() {
        let pdf = latex_profile(Program::PdfTex).unwrap();
        let xe = latex_profile(Program::XeTex).unwrap();
        assert_eq!((pdf.format, pdf.page_prefix), ("pdflatex", "engine"));
        assert_eq!((xe.format, xe.page_prefix), ("xelatex", "engine-xelatex"));
    }

    #[test]
    fn only_the_captured_main_header_can_select_xetex() {
        let directory = tempfile::tempdir().unwrap();
        let mut job = Job {
            root: Utf8Path::from_path(directory.path()).unwrap().to_owned(),
            toplevel: "main.tex".into(),
            rev: 1,
            build_root: "build".into(),
            sources: BTreeMap::new(),
            pages_first: false,
        };
        let xe = if cfg!(feature = "xelatex") {
            Program::XeTex
        } else {
            Program::PdfTex
        };
        fs::write(job.root.join(&job.toplevel), "% !TEX program = xelatex\n").unwrap();
        assert_eq!(job.program(), xe);
        job.sources
            .insert("part.tex".into(), "% !TEX program = xetex".into());
        for header in [
            "",
            "% !TEX program = pdflatex\n% !TEX program = xelatex",
            "% !TEX program = luatex",
            "% !TEX program = lualatex",
            "% !TEX program = xelatex --shell-escape",
            "% !TEX program = /bin/xelatex",
            "% !TEX program = xetex; echo hello",
            "% !TEX root = xelatex",
            "% Example: !TEX program = xetex",
            "\\input{part}\n% !TEX program = xetex",
        ] {
            job.sources.insert(job.toplevel.clone(), header.into());
            assert_eq!(job.program(), Program::PdfTex, "{header}");
        }
        job.sources.insert(
            job.toplevel.clone(),
            "\u{feff}% Title\r\n\r\n  %!TeX Program= XeTeX\r\n".into(),
        );
        assert_eq!(job.program(), xe);
    }

    /// True if the test can use the LaTeX of this machine.
    fn has_latex() -> bool {
        let found = Texmf::discover()
            .find("article.cls", FileKind::Tex)
            .is_some();
        if !found {
            eprintln!("skipped: LaTeX is not installed");
        }
        found
    }

    /// A project that is built again and again like in the daemon.
    struct Project {
        directory: tempfile::TempDir,
        slot: Option<EngineBackend>,
        stop: Arc<AtomicBool>,
        time_limit: Duration,
        rev: u64,
    }

    impl Project {
        fn new() -> Self {
            Self {
                directory: tempfile::tempdir().unwrap(),
                slot: None,
                stop: Arc::default(),
                time_limit: Duration::from_secs(600),
                rev: 0,
            }
        }

        fn root(&self) -> &Utf8Path {
            Utf8Path::from_path(self.directory.path()).unwrap()
        }

        async fn build(&mut self, files: &[(&str, &str)]) -> Result<Build> {
            let build = self.build_or_stop(files).await?;
            build.context("the run was stopped")
        }

        async fn build_or_stop(&mut self, files: &[(&str, &str)]) -> Result<Option<Build>> {
            self.rev += 1;
            // Every build gets a new copy of the inputs.
            let root = self.root().join(format!("input-{}", self.rev));
            let mut sources = BTreeMap::new();
            fs::create_dir_all(&root)?;
            for (name, text) in files {
                fs::write(root.join(name), text)?;
                sources.insert(Utf8PathBuf::from(name), (*text).to_owned());
            }
            let job = Job {
                root,
                toplevel: "main.tex".into(),
                rev: self.rev,
                build_root: self.root().join("build"),
                sources,
                pages_first: true,
            };
            EngineBackend::for_document(&mut self.slot, "main.tex".into(), &self.stop)?
                .build(job, self.time_limit)
                .await
        }

        fn text(&self, build: &Build, page: usize) -> String {
            let path = self
                .root()
                .join("build")
                .join(&build.pages[page].pdf_artifact_path);
            lopdf::Document::load(path)
                .unwrap()
                .extract_text(&[1])
                .unwrap()
        }
    }

    const DOCUMENT: &str = r"\documentclass{article}
\begin{document}
\section{First}\label{first}
See page \pageref{last} and \cite{knuth}.
\newpage
\section{Second}
Some words.
\newpage
\section{Third}\label{last}
See section \ref{first}.
\newpage
\bibliographystyle{plain}
\bibliography{refs}
\end{document}
";
    const DATABASE: &str = "@book{knuth, author={Donald Knuth}, title={The TeXbook}, \
        publisher={Addison-Wesley}, year=1984}\n";

    #[cfg(feature = "xelatex")]
    #[tokio::test]
    async fn switching_programs_replaces_the_session_and_reuses_only_its_pages() {
        let texmf = Texmf::discover();
        if !has_latex()
            || texmf.find("xelatex.ini", FileKind::Tex).is_none()
            || texmf
                .find("lmroman10-regular.otf", FileKind::TrueType)
                .is_none()
        {
            eprintln!("skipped: XeLaTeX and Latin Modern are required");
            return;
        }
        let mut project = Project::new();
        let document = r"\documentclass{article}
\begin{document}
\ifdefined\XeTeXversion Café\else Classic\fi
\newpage Second page.
\end{document}
";
        let first = project.build(&[("main.tex", document)]).await.unwrap();
        assert!(project.text(&first, 0).contains("Classic"));
        let source = format!("% !TEX program = xelatex\n{document}");
        let xe = project.build(&[("main.tex", &source)]).await.unwrap();
        assert_eq!(xe.diagnostics, []);
        assert_eq!(
            (xe.external_processes, xe.resumed_pages, xe.reused_pages),
            (0, 0, 0)
        );
        assert_eq!(xe.pages.len(), 2);
        assert_ne!(xe.pages[0].page_id, first.pages[0].page_id);
        let preview = project.text(&xe, 0);
        assert!(preview.contains("Café"), "{preview}");
        finish_writing(&xe.pdf_path).await;
        let whole = lopdf::Document::load(&xe.pdf_path).unwrap();
        assert_eq!(whole.get_pages().len(), 2);
        assert!(whole.extract_text(&[1]).unwrap().contains("Café"));

        let edited = source
            .replace("xelatex", "xetex")
            .replace("Second", "Changed");
        let changed = project.build(&[("main.tex", &edited)]).await.unwrap();
        assert_eq!(changed.reused_pages, 1);
        assert_eq!(changed.pages[0].page_id, xe.pages[0].page_id);
        assert!(project.text(&changed, 1).contains("Changed"));

        let last = project.build(&[("main.tex", document)]).await.unwrap();
        assert_eq!((last.resumed_pages, last.reused_pages), (0, 0));
        assert_eq!(first.pages[0].page_id, last.pages[0].page_id);
        assert!(project.text(&last, 0).contains("Classic"));
        finish_writing(&last.pdf_path).await;
    }

    #[tokio::test]
    async fn index_entries_follow_the_page_of_their_write() {
        if !has_latex() {
            return;
        }
        let source = r"\documentclass{article}
\usepackage{makeidx}
\makeindex
\begin{document}
First\index{entry}.
\clearpage
Second.
\printindex
\end{document}
";
        let mut project = Project::new();
        let check = |project: &Project, build: &Build, item: &str| {
            assert_eq!(build.external_processes, 0);
            assert_eq!(build.diagnostics, []);
            assert_eq!(build.pages.len(), 3);
            let last = project.text(build, 2);
            assert!(last.contains(item), "{last}");
        };
        let first = project.build(&[("main.tex", source)]).await.unwrap();
        check(&project, &first, "entry, 1");
        let edited = source
            .replace(r"First\index{entry}", "First")
            .replace("Second.", r"Second\index{entry}.");
        let second = project.build(&[("main.tex", &edited)]).await.unwrap();
        check(&project, &second, "entry, 2");
        let mut fresh = Project::new();
        let clean = fresh.build(&[("main.tex", &edited)]).await.unwrap();
        check(&fresh, &clean, "entry, 2");
        assert_eq!(second.pages[2].page_id, clean.pages[2].page_id);
    }

    #[tokio::test]
    async fn an_edit_changes_only_its_own_page() {
        if !has_latex() {
            return;
        }
        let mut project = Project::new();
        let files = [("main.tex", DOCUMENT), ("refs.bib", DATABASE)];
        let first = project.build(&files).await.unwrap();
        assert_eq!(first.diagnostics, []);
        assert_eq!(first.pages.len(), 4);
        let text = project.text(&first, 0);
        assert!(text.contains("See page 3 and [1]."), "{text}");
        let text = project.text(&first, 3);
        assert!(text.contains("Addison-Wesley"), "{text}");
        assert!(first.inputs.contains(&"refs.bib".into()));
        // The preview is published before the file of the whole document is there.
        let build_root = project.root().join("build");
        assert!(crate::pdf_export::validated_recipe(&build_root, &first.pdf_path).unwrap());
        finish_writing(&first.pdf_path).await;
        let whole = lopdf::Document::load(&first.pdf_path).unwrap();
        assert_eq!(whole.get_pages().len(), 4);

        let edited = DOCUMENT.replace("Some words.", "Some other words.");
        let files = [("main.tex", edited.as_str()), ("refs.bib", DATABASE)];
        let second = project.build(&files).await.unwrap();
        assert_eq!(second.external_processes, 0);
        assert_eq!(
            (second.passes, second.resumed_pages, second.reused_pages),
            (1, 1, 3)
        );
        // Only the second page was typeset again.
        assert_eq!((second.resumed_passes, second.kept_pages), (1, 2));
        assert_eq!(second.tail_mismatch, None);
        let ids = |build: &Build| -> Vec<String> {
            build
                .pages
                .iter()
                .map(|page| page.page_id.clone())
                .collect()
        };
        let (old, new) = (ids(&first), ids(&second));
        let same: Vec<bool> = old.iter().zip(&new).map(|(old, new)| old == new).collect();
        assert_eq!(same, [true, false, true, true]);
        assert!(project.text(&second, 1).contains("Some other words."));
        assert!(project.text(&second, 2).contains("See section 1."));

        let map: Vec<PageSyncMapArtifact> = serde_json::from_slice(
            &fs::read(project.root().join("build/rev-2/page-syncmap.json")).unwrap(),
        )
        .unwrap();
        let words: Vec<&str> = map[1]
            .items
            .iter()
            .map(|item| &edited[item.start_utf8 as usize..item.end_utf8 as usize])
            .collect();
        assert!(words.contains(&"Some other words."), "{words:?}");
    }

    #[tokio::test]
    async fn errors_have_a_line_and_do_not_end_the_preview() {
        if !has_latex() {
            return;
        }
        let mut project = Project::new();
        let wrong = DOCUMENT.replace("Some words.", "Some \\nothing words.");
        let build = project
            .build(&[("main.tex", &wrong), ("refs.bib", DATABASE)])
            .await
            .unwrap();
        assert_eq!(build.pages.len(), 4);
        let error = &build.diagnostics[0];
        assert_eq!(error.message, "Undefined control sequence: \\nothing");
        assert_eq!(
            (error.file.as_deref(), error.line),
            (Some("main.tex"), Some(7))
        );

        assert!(project.build(&[("main.tex", "\\relax")]).await.is_err());

        // An unfinished text with a package that is not installed.
        let (start, _) = DOCUMENT.split_once("\\section{Third}").unwrap();
        let start = start.replacen('\n', "\\usepackage{no-such-package}\n", 1);
        let build = project
            .build(&[("main.tex", &start), ("refs.bib", DATABASE)])
            .await
            .unwrap();
        assert_eq!(build.pages.len(), 2);
        let messages: Vec<&str> = build
            .diagnostics
            .iter()
            .filter(|item| item.level == DiagnosticLevel::Error)
            .map(|item| item.message.as_str())
            .collect();
        assert_eq!(
            messages,
            [
                "LaTeX Error: File `no-such-package.sty' not found",
                "The main file has no end"
            ]
        );

        let build = project
            .build(&[("main.tex", DOCUMENT), ("refs.bib", DATABASE)])
            .await
            .unwrap();
        assert_eq!(build.diagnostics, []);
    }

    #[tokio::test]
    async fn a_run_can_be_stopped_and_has_a_time_limit() {
        if !has_latex() {
            return;
        }
        let mut project = Project::new();
        let files = [("main.tex", DOCUMENT), ("refs.bib", DATABASE)];
        project.build(&files).await.unwrap();

        let endless = DOCUMENT.replace("Some words.", "\\def\\x{\\x}\\x");
        let endless = [("main.tex", endless.as_str()), ("refs.bib", DATABASE)];
        let stop = project.stop.clone();
        let user = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::Relaxed);
        });
        assert!(project.build_or_stop(&endless).await.unwrap().is_none());
        user.join().unwrap();
        project.stop.store(false, Ordering::Relaxed);

        // The pages before the edit are still there.
        let build = project.build(&files).await.unwrap();
        assert_eq!((build.resumed_pages, build.pages.len()), (1, 4));

        project.time_limit = Duration::from_millis(200);
        let error = project.build(&endless).await.unwrap_err();
        assert!(error.to_string().contains("did not end"), "{error}");
        project.time_limit = Duration::from_secs(600);
        assert_eq!(project.build(&files).await.unwrap().pages.len(), 4);
    }

    #[test]
    fn output_names_stay_in_the_directory() {
        assert_eq!(inner_path("./a/b.aux").as_deref(), Some("a/b.aux".into()));
        assert_eq!(inner_path("../b.aux"), None);
        assert_eq!(inner_path("/etc/b.aux"), None);
    }
}
