//! Builds one document until its auxiliary files settle.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{Read as _, Seek as _, SeekFrom},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};

use crate::{
    diagnostics::{Message, Severity, parse_transcript},
    figures::{LIFE, Lent},
    mirror::{FileMap, Mirror, SourceFile},
    platform,
    session::{
        Cancel, Converter, DraftDocument, DraftRequest, EngineCommand, EngineSession, FinishedRun,
        MIN_DRAFT_DELAY, Mark, ReadLog, RunError, SessionLimits,
    },
};

const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// A pass shorter than this is not worth publishing before the next one ends.
const MIN_DRAFT_PASS: Duration = Duration::from_millis(400);

/// Outputs that the engine never reads back.
const PRESENTATION: [&str; 6] = ["pdf", "log", "synctex", "xdv", "dvi", "fls"];

/// Finished builds that an undo can bring back without running the engine.
const EARLIER_BUILDS: usize = 8;
const EARLIER_BUILD_BYTES: u64 = 256 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    PdfLatex,
    XeLatex,
    LuaLatex,
    /// DVI output converted through PostScript, for EPS and PSTricks documents.
    LatexDvips,
}

impl EngineKind {
    pub fn program(self) -> &'static str {
        match self {
            Self::PdfLatex => "pdflatex",
            Self::XeLatex => "xelatex",
            Self::LuaLatex => "lualatex",
            Self::LatexDvips => "latex",
        }
    }

    fn output_extension(self) -> &'static str {
        match self {
            Self::PdfLatex | Self::LuaLatex => "pdf",
            Self::XeLatex => "xdv",
            Self::LatexDvips => "dvi",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DocumentConfig {
    /// Private directory that the builder may create and replace.
    pub workspace: Utf8PathBuf,
    pub engine: EngineKind,
    /// Engine executable, or a name to find on `PATH`.
    pub program: Option<Utf8PathBuf>,
    pub toplevel: Utf8PathBuf,
    /// Directory to run in, relative to the project root.
    pub directory: Utf8PathBuf,
    /// Lets the document run any command. That is only safe if its author is trusted.
    pub shell_escape: bool,
    pub synctex: bool,
    pub max_passes: usize,
    pub limits: SessionLimits,
    /// Fixed document date in seconds since the epoch, for reproducible output.
    pub epoch: Option<u64>,
}

impl DocumentConfig {
    pub fn new(workspace: Utf8PathBuf, engine: EngineKind, toplevel: Utf8PathBuf) -> Self {
        Self {
            directory: toplevel
                .parent()
                .map(Utf8Path::to_owned)
                .unwrap_or_default(),
            workspace,
            engine,
            program: None,
            toplevel,
            shell_escape: false,
            synctex: true,
            max_passes: 5,
            limits: SessionLimits::default(),
            epoch: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PassReport {
    pub resumed_ms: f64,
    pub total_ms: f64,
    pub wall_ms: f64,
    pub status: i32,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ToolReport {
    pub program: String,
    pub wall_ms: f64,
    pub success: bool,
    /// Whether the installed program ran, and not the one that runs in this process.
    pub installed: bool,
}

#[derive(Debug, Clone)]
pub struct BuildReport {
    /// The PDF inside the workspace, if the engine produced one.
    pub pdf: Option<Utf8PathBuf>,
    pub synctex: Option<Utf8PathBuf>,
    pub messages: Vec<Message>,
    /// Project files whose content influenced the output.
    pub inputs: BTreeSet<Utf8PathBuf>,
    pub installed_inputs: BTreeSet<Utf8PathBuf>,
    pub passes: Vec<PassReport>,
    pub tools: Vec<ToolReport>,
    /// Another pass would read the same auxiliary files again.
    pub converged: bool,
    /// No input of the previous build changed.
    pub unchanged: bool,
}

/// Turns PostScript into PDF. TeX Live for Windows has only Ghostscript itself.
pub const PS2PDF: (&str, &[&str]) = if cfg!(windows) {
    let arguments = &[
        "-q",
        "-P-",
        "-dSAFER",
        "-sDEVICE=pdfwrite",
        "-o",
        ".pdf",
        ".ps",
    ];
    ("rungs", arguments)
} else {
    ("ps2pdf", &[".ps", ".pdf"])
};

impl BuildReport {
    pub fn has_errors(&self) -> bool {
        self.messages
            .iter()
            .any(|message| message.severity == Severity::Error)
    }
}

#[derive(Clone)]
struct ToolState {
    request: blake3::Hash,
    outputs: Vec<Utf8PathBuf>,
    success: bool,
}

/// Everything a finished build left behind.
struct EarlierBuild {
    project: FileMap,
    generated: FileMap,
    tools: BTreeMap<Utf8PathBuf, ToolState>,
    run: FinishedRun,
    report: BuildReport,
    /// Outputs that are not tracked, and where this build's versions are.
    outputs: Vec<(Utf8PathBuf, Utf8PathBuf)>,
    bytes: u64,
}

impl Drop for EarlierBuild {
    fn drop(&mut self) {
        for (_, kept) in &self.outputs {
            let _ = fs::remove_file(kept);
        }
    }
}

pub struct DocumentBuilder {
    config: DocumentConfig,
    mirror: Mirror,
    session: EngineSession,
    /// Last bibliography or index run by the file it was requested from.
    /// What commands of the document have written, apart from what TeX has.
    made_by_commands: BTreeSet<Utf8PathBuf>,
    tools: BTreeMap<Utf8PathBuf, ToolState>,
    last: Option<(FinishedRun, BuildReport)>,
    /// What the last finished pass read, and its engine CPU time.
    finished: Option<(Arc<ReadLog>, Duration)>,
    /// How long the last conversion to PDF took.
    conversion: Duration,
    /// The most recent one comes first.
    earlier: VecDeque<EarlierBuild>,
}

impl DocumentBuilder {
    pub fn new(config: DocumentConfig) -> Result<Self> {
        let stem = config
            .toplevel
            .file_stem()
            .context("the toplevel document has no file name")?;
        let program = match &config.program {
            Some(program) => program.clone(),
            None => {
                let name = config.engine.program();
                Utf8PathBuf::from_path_buf(
                    which::which(name).with_context(|| format!("`{name}` is not installed"))?,
                )
                .map_err(|_| anyhow::anyhow!("the path of `{name}` is not UTF-8"))?
            }
        };
        let mut args = vec![
            "-interaction=nonstopmode".to_owned(),
            "-file-line-error".to_owned(),
            if config.shell_escape {
                "-shell-escape".to_owned()
            } else {
                // The TeX Live default: only vetted converters such as epstopdf.
                "-shell-restricted".to_owned()
            },
        ];
        if config.synctex {
            args.push("-synctex=-1".to_owned());
        }
        if config.engine == EngineKind::XeLatex {
            args.push("-no-pdf".to_owned());
        }
        let use_checkpoints =
            crate::session::checkpoints_supported() && config.limits.use_checkpoints;
        if !use_checkpoints {
            args.push("-recorder".to_owned());
        }
        let argument = config
            .toplevel
            .strip_prefix(&config.directory)
            .unwrap_or(&config.toplevel);
        // A leading dash would be read as an option.
        args.push(format!("./{argument}").replace("././", "./"));
        let mirror = Mirror::create(&config.workspace)?;
        let command = EngineCommand {
            program,
            args,
            recorder: config.directory.join(format!("{stem}.fls")),
            directory: config.directory.clone(),
            unrestricted: config.shell_escape,
            hides_reads: config.engine == EngineKind::LuaLatex,
        };
        let mut session = EngineSession::start(mirror.root(), command, config.limits.clone())?;
        if let Some(epoch) = config.epoch {
            session = session.with_epoch(epoch);
        }
        Ok(Self {
            config,
            mirror,
            session,
            made_by_commands: BTreeSet::new(),
            tools: BTreeMap::new(),
            last: None,
            finished: None,
            conversion: Duration::ZERO,
            earlier: VecDeque::new(),
        })
    }

    pub fn config(&self) -> &DocumentConfig {
        &self.config
    }

    pub fn workspace(&self) -> &Utf8Path {
        self.mirror.root()
    }

    /// Whether later builds start from checkpoints. Waits for an engine that is being prepared.
    pub fn wait_for_checkpoints(&self) -> bool {
        self.session.wait_for_checkpoints()
    }

    /// Whether pictures are being recorded for later drafts.
    pub fn is_recording(&mut self) -> bool {
        self.session.is_recording()
    }

    pub fn checkpoint_count(&self) -> usize {
        self.session.checkpoint_count()
    }

    fn job_file(&self, extension: &str) -> Utf8PathBuf {
        let stem = self.config.toplevel.file_stem().unwrap_or("texput");
        self.config.directory.join(format!("{stem}.{extension}"))
    }

    /// Reflects `sources`, then runs the engine until its inputs settle.
    pub fn build(
        &mut self,
        sources: &[SourceFile],
        cancel: &Cancel,
    ) -> Result<BuildReport, RunError> {
        self.build_with_drafts(sources, None, cancel)
    }

    /// Like [`Self::build`], but also delivers PDFs with the first pages of the
    /// document while a slow build is running. Every page in them is complete,
    /// though references may be outdated. The receiver owns the files.
    pub fn build_with_drafts(
        &mut self,
        sources: &[SourceFile],
        mut deliver: Option<&mut dyn FnMut(DraftDocument)>,
        cancel: &Cancel,
    ) -> Result<BuildReport, RunError> {
        let before = self.mirror.files().clone();
        let changed = self.mirror.sync(sources)?;
        self.session.note_changes(&changed, self.mirror.files());
        self.session.note_edits(&changed, &before);
        self.session.set_project(self.mirror.project().keys());
        // A command can have looked for a new file.
        if self.config.shell_escape && changed.iter().any(|path| !before.contains_key(path)) {
            self.session.reset();
            self.last = None;
        }
        self.session.check_installed_files();
        if !changed.is_empty()
            && let Some(report) = self.recall()?
        {
            return Ok(report);
        }
        let mark = first_edit(&before, self.mirror.files(), &changed);
        let (mut passes, mut tools) = (Vec::new(), Vec::new());
        let mut edited = changed.clone();
        let native = self.job_file(self.config.engine.output_extension());
        if let Some((run, report)) = self.last.take() {
            // The engine never sees a bibliography database, only its result.
            let updated = self.run_tools(&run, &mut tools, cancel);
            let updated = match updated {
                Ok(updated) => updated,
                Err(error) => {
                    self.last = Some((run, report));
                    return Err(error);
                }
            };
            self.session.note_changes(&updated, self.mirror.files());
            edited.extend(updated);
            if run.log.mismatches(self.mirror.files()).is_empty() {
                self.last = Some((run, report.clone()));
                return Ok(BuildReport {
                    unchanged: true,
                    passes,
                    tools,
                    ..report
                });
            }
        }

        // Drafts wait for edits, but not for files that the engine never reads.
        let mut expected = self
            .finished
            .as_ref()
            .map(|(_, total)| *total + self.conversion / 2);
        edited.retain(|path| {
            self.finished
                .as_ref()
                .is_some_and(|(log, _)| log.probed(path))
        });
        let mut converged = false;
        let mut retried = false;
        let mut last_run = None;
        while passes.len() < self.config.max_passes {
            // Later passes repeat the same pages with better references, which
            // can be on any of them.
            let first = passes.is_empty();
            let drafts = deliver.as_deref_mut().map(|deliver| DraftRequest {
                output: native.clone(),
                converter: self.converter(),
                edits: if first {
                    edit_ends(&before, self.mirror.files(), &edited)
                } else {
                    Vec::new()
                },
                delay: if first && expected.is_some() {
                    Duration::ZERO
                } else {
                    MIN_DRAFT_DELAY
                },
                expected,
                deliver,
            });
            let result = self
                .session
                .run(self.mirror.files(), mark.as_ref(), drafts, cancel);
            if result.is_err() {
                self.repair()?;
            }
            let mut run = match result {
                Ok(run) => run,
                // A resumed process may have hit a limit of its frozen parent.
                Err(RunError::Crashed(detail)) if !retried => {
                    tracing::warn!("restarting the engine from a cold state: {detail}");
                    retried = true;
                    self.session.reset();
                    continue;
                }
                Err(error) => return Err(error),
            };
            passes.push(PassReport {
                resumed_ms: run.resumed_at.as_secs_f64() * 1e3,
                total_ms: run.total.as_secs_f64() * 1e3,
                wall_ms: run.wall.as_secs_f64() * 1e3,
                status: run.status,
            });
            let mut updated = self.absorb(&run)?;
            let made = self.absorb_files_of_commands(&run)?;
            updated.extend(made.iter().cloned());
            updated.extend(self.run_tools(&run, &mut tools, cancel)?);
            updated.extend(self.drop_stale_outputs(&run)?);
            // If a command writes something else each time, the document would never settle.
            let settled = if self.config.shell_escape && passes.len() > 1 {
                &made
            } else {
                &BTreeSet::new()
            };
            self.session.adopt(&mut run, self.mirror.files(), settled);
            self.session.note_changes(&updated, self.mirror.files());
            let mismatches = run.log.mismatches(self.mirror.files());
            converged = mismatches.is_empty();
            if passes.len() == self.config.max_passes && !converged {
                tracing::warn!(?mismatches, "the document changes in every pass");
            }
            let produced = run.written.contains(&native);
            self.finished = Some((run.log.clone(), run.total));
            expected = Some(run.total + self.conversion / 2);
            // What the next pass takes is what a reader would wait for.
            let rest = run.total.saturating_sub(self.session.resumes_at());
            let slow = rest + self.conversion >= MIN_DRAFT_PASS;
            last_run = Some(run);
            if converged || !produced {
                break;
            }
            if slow
                && passes.len() < self.config.max_passes
                && let Some(deliver) = &mut deliver
                && let Some(draft) = self.session.keep(&native)
            {
                let converted = match self.converter() {
                    None => true,
                    Some(converter) => {
                        let converted = converter(&draft, cancel);
                        let _ = fs::remove_file(&draft);
                        converted.is_ok()
                    }
                };
                if converted {
                    deliver(DraftDocument {
                        pdf: draft.with_extension("pdf"),
                        complete: true,
                    });
                }
            }
        }
        let run = last_run.context("the document was never executed")?;
        if run.written.contains(&native)
            && let Some(converter) = self.converter()
        {
            let start = Instant::now();
            let installed = converter(&self.mirror.root().join(&native), cancel)?;
            self.conversion = start.elapsed();
            tools.push(ToolReport {
                program: match self.config.engine {
                    EngineKind::LatexDvips => "dvips",
                    _ => "xdvipdfmx",
                }
                .to_owned(),
                wall_ms: self.conversion.as_secs_f64() * 1e3,
                success: true,
                installed,
            });
        }
        let report = self.report(&run, passes, tools, converged);
        if converged {
            self.remember(&run, &report);
            // Ghostscript would have to convert each picture again.
            if deliver.is_some() && self.config.engine != EngineKind::LatexDvips {
                let converter = self.converter();
                self.session.record_pictures(&run, &native, converter);
            }
        }
        self.last = converged.then(|| (run, report.clone()));
        Ok(report)
    }

    /// Keeps a finished build for the case that its sources come back.
    fn remember(&mut self, run: &FinishedRun, report: &BuildReport) {
        let project = self.mirror.project().clone();
        self.earlier.retain(|build| build.project != project);
        let mut build = EarlierBuild {
            project,
            generated: self.mirror.generated(),
            tools: self.tools.clone(),
            run: run.clone(),
            report: report.clone(),
            outputs: Vec::new(),
            bytes: 0,
        };
        for extension in PRESENTATION {
            let output = self.job_file(extension);
            if let Ok(metadata) = fs::metadata(self.mirror.root().join(&output)) {
                let Some(kept) = self.session.keep(&output) else {
                    return;
                };
                build.outputs.push((output, kept));
                build.bytes += metadata.len();
            }
        }
        self.earlier.push_front(build);
        let mut bytes = 0;
        let count = self
            .earlier
            .iter()
            .take_while(|build| {
                bytes += build.bytes;
                bytes <= EARLIER_BUILD_BYTES
            })
            .count();
        self.earlier.truncate(count.min(EARLIER_BUILDS));
    }

    /// Returns to an earlier build of exactly these sources.
    fn recall(&mut self) -> Result<Option<BuildReport>, RunError> {
        let position = self
            .earlier
            .iter()
            .position(|build| build.project == *self.mirror.project());
        let Some(build) = position.and_then(|position| self.earlier.remove(position)) else {
            return Ok(None);
        };
        if !build.run.log.installed_files_hold(self.mirror.files()) {
            return Ok(None);
        }
        let Some(restored) = self.mirror.restore_generated(&build.generated)? else {
            return Ok(None);
        };
        self.session.note_changes(&restored, self.mirror.files());
        for extension in PRESENTATION {
            let output = self.job_file(extension);
            match build.outputs.iter().find(|(path, _)| *path == output) {
                Some((_, kept)) => self.mirror.place(&output, kept)?,
                None => {
                    let _ = fs::remove_file(self.mirror.root().join(&output));
                }
            }
        }
        self.tools = build.tools.clone();
        self.finished = Some((build.run.log.clone(), build.run.total));
        self.last = Some((build.run.clone(), build.report.clone()));
        let report = BuildReport {
            passes: Vec::new(),
            tools: Vec::new(),
            ..build.report.clone()
        };
        self.earlier.push_front(build);
        Ok(Some(report))
    }

    fn repair(&mut self) -> Result<()> {
        let presentation = PRESENTATION.map(|extension| self.job_file(extension));
        self.mirror
            .repair(|path| presentation.iter().any(|output| path == output))
    }

    /// Presentation outputs are never read back, and hashing them is not free.
    fn is_presentation(&self, path: &Utf8Path) -> bool {
        PRESENTATION
            .iter()
            .any(|extension| path == self.job_file(extension))
    }

    fn absorb(&mut self, run: &FinishedRun) -> Result<BTreeSet<Utf8PathBuf>> {
        let mut paths = run
            .written
            .union(&run.removed)
            .filter(|path| !self.is_presentation(path))
            .cloned()
            .collect::<BTreeSet<_>>();
        if run.subprocesses {
            let mut made = run.log.unknown_files(self.mirror.files());
            made.retain(|path| {
                !self.is_presentation(path) && self.mirror.root().join(path).is_file()
            });
            // The document may have looked for them before they were there. The next pass finds them.
            self.made_by_commands.extend(made.iter().cloned());
            paths.extend(made);
        }
        self.mirror.absorb(paths.iter().map(Utf8PathBuf::as_path))
    }

    /// Finds what programs that the document has started have written.
    fn absorb_files_of_commands(&mut self, run: &FinishedRun) -> Result<BTreeSet<Utf8PathBuf>> {
        if !run.subprocesses {
            return Ok(BTreeSet::new());
        }
        let read = run.log.read_by_engine().map(Utf8Path::to_owned).collect();
        let mut made = self.mirror.changed_files(&read)?;
        made.retain(|path| !self.is_presentation(path) && !run.written.contains(path));
        self.mirror.absorb(made.iter().map(Utf8PathBuf::as_path))?;
        self.made_by_commands.extend(made.iter().cloned());
        Ok(made)
    }

    fn drop_stale_outputs(&mut self, run: &FinishedRun) -> Result<BTreeSet<Utf8PathBuf>> {
        let mut keep = run.written.clone();
        keep.extend(
            self.tools
                .values()
                .flat_map(|state| state.outputs.iter().cloned()),
        );
        // Commands can read what other commands have made.
        keep.extend(self.made_by_commands.iter().cloned());
        // Files made by helper programs are identified by having been read.
        keep.extend(run.log.project_inputs().map(Utf8Path::to_owned));
        self.mirror.retain_generated(&keep)
    }

    fn run_tools(
        &mut self,
        run: &FinishedRun,
        reports: &mut Vec<ToolReport>,
        cancel: &Cancel,
    ) -> Result<BTreeSet<Utf8PathBuf>, RunError> {
        let mut changed = BTreeSet::new();
        let mut active = BTreeSet::new();
        let requests = run
            .written
            .iter()
            .filter_map(|path| self.tool_request(run, path))
            .collect::<Vec<_>>();
        for request in requests {
            active.insert(request.source.clone());
            if self
                .tools
                .get(&request.source)
                .is_some_and(|state| state.request == request.key)
            {
                continue;
            }
            let previous = request
                .outputs
                .iter()
                .map(|path| (path.clone(), self.mirror.files().get(path).cloned()))
                .collect::<Vec<_>>();
            // Tools truncate their output in place, so give them a new inode.
            for path in &request.outputs {
                let _ = fs::remove_file(self.mirror.root().join(path));
            }
            let start = Instant::now();
            let result = run_tool(
                &request,
                &self.mirror.root().join(&self.config.directory),
                cancel,
            );
            let success = match result {
                Ok(success) => success,
                Err(error) => {
                    for (path, version) in previous {
                        self.mirror.restore(&path, version)?;
                    }
                    return Err(error);
                }
            };
            reports.push(ToolReport {
                program: request.program.to_owned(),
                wall_ms: start.elapsed().as_secs_f64() * 1e3,
                success,
                installed: true,
            });
            let result = &request.outputs[0];
            changed.extend(
                self.mirror
                    .absorb(request.outputs.iter().map(Utf8PathBuf::as_path))?,
            );
            // BibTeX also fails for harmless reasons, such as repeated entries.
            // Only a result without content gives way to the previous file.
            let useful = self
                .mirror
                .files()
                .get(result)
                .and_then(|version| version.bytes.as_deref())
                .is_some_and(|bytes| {
                    success
                        || [&b"\\bibitem"[..], b"\\entry{", b"\\item"]
                            .iter()
                            .any(|needle| contains(bytes, needle))
                });
            // RevTeX writes a database of its own. When a paper comes with the finished
            // bibliography only, BibTeX lists nothing but the entries of that one.
            let entries = |files: &FileMap| {
                let bytes = files.get(result)?.bytes.as_deref()?;
                Some(bytes.windows(8).filter(|part| part == b"\\bibitem").count())
            };
            let incomplete = !success
                && entries(self.mirror.project()) > entries(self.mirror.files())
                && request.outputs.iter().any(|path| {
                    let version = self.mirror.files().get(path);
                    version
                        .and_then(|version| version.bytes.as_deref())
                        .is_some_and(|bytes| contains(bytes, b"I couldn't open database file"))
                });
            if incomplete {
                self.mirror.restore(result, None)?;
                changed.insert(result.clone());
            } else if !useful && previous.iter().any(|(_, version)| version.is_some()) {
                for (path, version) in previous {
                    self.mirror.restore(&path, version)?;
                    changed.insert(path);
                }
            }
            self.tools.insert(
                request.source,
                ToolState {
                    request: request.key,
                    outputs: request.outputs,
                    success,
                },
            );
        }
        self.tools.retain(|source, _| active.contains(source));
        Ok(changed)
    }

    fn tool_request(&self, run: &FinishedRun, path: &Utf8Path) -> Option<ToolRequest> {
        let files = self.mirror.files();
        let directory = &self.config.directory;
        let name = path.strip_prefix(directory).ok()?;
        // Tools run where the engine runs and take a job name there.
        if name.components().count() != 1 {
            return None;
        }
        let stem = name.file_stem()?.to_owned();
        let mut key = blake3::Hasher::new();
        match name.extension()? {
            "aux" => {
                let mut request = BibliographyRequest::default();
                request.read(files, directory, path, 0);
                if request.databases.is_empty() || !request.declared_directly {
                    return None;
                }
                for line in &request.lines {
                    key.update(line).update(b"\n");
                }
                let mut available = false;
                for database in &request.databases {
                    if let Some(version) = files.get(&directory.join(database)) {
                        available = true;
                        key.update(version.hash.as_bytes());
                    }
                }
                let result = directory.join(format!("{stem}.bbl"));
                // Papers are often shipped with only the finished bibliography.
                if !available && files.contains_key(&result) {
                    return None;
                }
                for style in &request.styles {
                    if let Some(version) = files.get(&directory.join(style)) {
                        key.update(version.hash.as_bytes());
                    }
                }
                Some(ToolRequest {
                    program: "bibtex",
                    argument: stem.clone(),
                    source: path.to_owned(),
                    key: key.finalize(),
                    outputs: vec![result, directory.join(format!("{stem}.blg"))],
                })
            }
            "bcf" => {
                key.update(files.get(path)?.hash.as_bytes());
                let mut available = false;
                for (path, version) in files.iter() {
                    if path.extension() == Some("bib") {
                        available = true;
                        key.update(version.hash.as_bytes());
                    }
                }
                let result = directory.join(format!("{stem}.bbl"));
                if !available && files.contains_key(&result) {
                    return None;
                }
                Some(ToolRequest {
                    program: "biber",
                    argument: stem.clone(),
                    source: path.to_owned(),
                    key: key.finalize(),
                    outputs: vec![result, directory.join(format!("{stem}.blg"))],
                })
            }
            "idx" => {
                let version = files.get(path)?;
                let result = directory.join(format!("{stem}.ind"));
                let wanted = run.log.probed(&result) || self.is_missed(&format!("{stem}.ind"));
                if !wanted || version.bytes.as_ref()?.is_empty() {
                    return None;
                }
                key.update(version.hash.as_bytes());
                Some(ToolRequest {
                    program: "makeindex",
                    argument: name.to_string(),
                    source: path.to_owned(),
                    key: key.finalize(),
                    outputs: vec![result, directory.join(format!("{stem}.ilg"))],
                })
            }
            _ => None,
        }
    }

    /// Whether LaTeX says that it has not found a file. Without checkpoints, only files that are there
    /// get recorded.
    fn is_missed(&self, name: &str) -> bool {
        let transcript = fs::read(self.mirror.root().join(self.job_file("log")));
        transcript.is_ok_and(|bytes| {
            String::from_utf8_lossy(&bytes).contains(&format!("No file {name}."))
        })
    }

    fn report(
        &self,
        run: &FinishedRun,
        passes: Vec<PassReport>,
        tools: Vec<ToolReport>,
        converged: bool,
    ) -> BuildReport {
        let root = self.mirror.root();
        let native = self.job_file(self.config.engine.output_extension());
        let pdf = run
            .written
            .contains(&native)
            .then(|| root.join(self.job_file("pdf")));
        let transcript = fs::read(root.join(self.job_file("log")))
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let mut messages = parse_transcript(&transcript, &self.config.directory);
        for (source, state) in &self.tools {
            if !state.success {
                messages.push(Message {
                    severity: Severity::Warning,
                    file: Some(source.clone()),
                    line: None,
                    text: "the bibliography or index tool reported errors".to_owned(),
                });
            }
        }
        if !converged && pdf.is_some() {
            messages.push(Message {
                severity: Severity::Warning,
                file: Some(self.config.toplevel.clone()),
                line: None,
                text: format!(
                    "auxiliary files still change after {} passes; references may be outdated",
                    passes.len()
                ),
            });
        }
        let synctex = root.join(self.job_file("synctex"));
        let mut inputs = run
            .log
            .project_inputs()
            .filter(|path| self.mirror.has_project_file(path))
            .map(Utf8Path::to_owned)
            .collect::<BTreeSet<_>>();
        // The engine only sees a formatted bibliography, not its sources.
        for path in self.mirror.files().keys() {
            if matches!(path.extension(), Some("bib" | "bst")) && !self.tools.is_empty() {
                inputs.insert(path.clone());
            }
        }
        BuildReport {
            pdf,
            synctex: synctex.exists().then_some(synctex),
            messages,
            inputs,
            installed_inputs: run.log.system_inputs().map(Utf8Path::to_owned).collect(),
            passes,
            tools,
            converged,
            unchanged: false,
        }
    }

    /// Other engines need another program to turn their output into a PDF.
    fn converter(&self) -> Option<Converter> {
        let steps: &[(&str, &[&str])] = match self.config.engine {
            EngineKind::PdfLatex | EngineKind::LuaLatex => return None,
            // Large images take most of the time, and nobody has to send the PDF anywhere. `-C 0x20`
            // leaves out the filter that is computed for all pixels before they are compressed.
            EngineKind::XeLatex => &[(
                "xdvipdfmx",
                &["-q", "-z", "1", "-C", "0x20", "-o", ".pdf", ".xdv"],
            )],
            EngineKind::LatexDvips => &[("dvips", &["-q", "-o", ".ps", ".dvi"]), PS2PDF],
        };
        let directory = self.mirror.root().join(&self.config.directory);
        let environment = self.session.converter_environment();
        let figures = self.session.converted_figures();
        let own = match self.config.engine {
            EngineKind::XeLatex => self.session.own_converter(&directory),
            _ => None,
        };
        Some(Arc::new(move |native, cancel| {
            // The names of these files can end up in the PDF.
            let native = native.strip_prefix(&directory).unwrap_or(native);
            // The programs truncate in place, and the file may be kept elsewhere.
            let _ = fs::remove_file(directory.join(native.with_extension("pdf")));
            if let Some(own) = &own
                && own(native, Instant::now() + TOOL_TIMEOUT, cancel)?
            {
                return Ok(false);
            }
            for (program, arguments) in steps {
                let mut command = Command::new(program);
                // A program that is stopped does not delete its temporary files.
                let lent = figures.lend().ok();
                if let Some(lent) = &lent {
                    command.env("TMPDIR", lent.folder());
                }
                if *program == "xdvipdfmx" {
                    if lent.is_some() {
                        // It also finds the figures there.
                        command.args(["-I", LIFE]);
                    }
                    // It can read past the end of large object streams in figures. That is harmless
                    // where glibc puts them between other data, and not in pages of their own.
                    command.env("MALLOC_MMAP_THRESHOLD_", (32 << 20).to_string());
                    command.env("MALLOC_TOP_PAD_", (64 << 20).to_string());
                }
                command
                    .current_dir(&directory)
                    .envs(environment.iter().map(|(name, value)| (name, value)));
                for argument in *arguments {
                    match argument.strip_prefix('.') {
                        Some(extension) => command.arg(native.with_extension(extension)),
                        None => command.arg(argument),
                    };
                }
                if let Some(reason) = run_command(&mut command, cancel)? {
                    return Err(RunError::Other(anyhow::anyhow!(
                        "`{program}` could not convert the engine output to PDF: {reason}"
                    )));
                }
                if let Some(Err(error)) = lent.map(Lent::give_back) {
                    tracing::warn!("converted figures are not kept: {error}");
                }
            }
            if steps.len() > 1 {
                let _ = fs::remove_file(directory.join(native.with_extension("ps")));
            }
            Ok(true)
        }))
    }
}

struct ToolRequest {
    program: &'static str,
    argument: String,
    source: Utf8PathBuf,
    key: blake3::Hash,
    /// The primary result comes first.
    outputs: Vec<Utf8PathBuf>,
}

/// The parts of an aux file tree that BibTeX reads.
#[derive(Default)]
struct BibliographyRequest {
    lines: Vec<Vec<u8>>,
    databases: BTreeSet<String>,
    styles: BTreeSet<String>,
    declared_directly: bool,
}

impl BibliographyRequest {
    fn read(&mut self, files: &FileMap, directory: &Utf8Path, path: &Utf8Path, depth: usize) {
        let Some(bytes) = files.get(path).and_then(|version| version.bytes.clone()) else {
            return;
        };
        for line in bytes.split(|byte| *byte == b'\n') {
            let argument = |command: &str| {
                line.strip_prefix(command.as_bytes())
                    .and_then(|rest| rest.split(|byte| *byte == b'}').next())
                    .map(|argument| String::from_utf8_lossy(argument).into_owned())
            };
            if let Some(names) = argument("\\bibdata{") {
                self.declared_directly |= depth == 0;
                self.databases.extend(
                    names
                        .split(',')
                        .map(|name| with_extension(name.trim(), "bib")),
                );
            } else if let Some(name) = argument("\\bibstyle{") {
                self.styles.insert(with_extension(name.trim(), "bst"));
            } else if let Some(name) = argument("\\@input{") {
                if depth < 8 {
                    self.read(files, directory, &directory.join(name), depth + 1);
                }
                continue;
            } else if !line.starts_with(b"\\citation{") {
                continue;
            }
            self.lines.push(line.to_vec());
        }
    }
}

fn with_extension(name: &str, extension: &str) -> String {
    if name.ends_with(&format!(".{extension}")) {
        name.to_owned()
    } else {
        format!("{name}.{extension}")
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The earliest edit in a file that had already been read.
fn first_edit(before: &FileMap, after: &FileMap, changed: &BTreeSet<Utf8PathBuf>) -> Option<Mark> {
    changed.iter().find_map(|path| {
        let offset = before.get(path)?.first_difference(after.get(path)?)?;
        Some(Mark {
            path: path.clone(),
            offset,
        })
    })
}

/// Where the edited range of each file ends. A file without comparable content
/// counts as edited throughout, so that any read of it is enough.
fn edit_ends(
    before: &FileMap,
    after: &FileMap,
    edited: &BTreeSet<Utf8PathBuf>,
) -> Vec<(Utf8PathBuf, usize)> {
    edited
        .iter()
        .filter_map(|path| {
            let new = after.get(path)?;
            let end = match before.get(path) {
                Some(old) => old.last_difference(new).unwrap_or(1),
                None => new.bytes.as_ref().map_or(1, |bytes| bytes.len()),
            };
            Some((path.clone(), end))
        })
        .collect()
}

fn run_tool(
    request: &ToolRequest,
    directory: &Utf8Path,
    cancel: &Cancel,
) -> Result<bool, RunError> {
    let mut command = Command::new(request.program);
    command.current_dir(directory).arg(&request.argument);
    if request.program == "biber" {
        command.arg("--quiet");
    }
    let failure = run_command(&mut command, cancel)?;
    if let Some(reason) = &failure {
        tracing::debug!("`{}` failed: {reason}", request.program);
    }
    Ok(failure.is_none())
}

/// Runs a helper. A missing or failing helper is reported, not fatal.
/// The end of what a program wrote to `file`.
fn last_words(file: &mut fs::File) -> std::io::Result<String> {
    const BYTES: u64 = 500;
    let start = file.metadata()?.len().saturating_sub(BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// Returns why the program failed, if it did.
fn run_command(command: &mut Command, cancel: &Cancel) -> Result<Option<String>, RunError> {
    let mut said = tempfile::tempfile().ok();
    let errors = said.as_ref().and_then(|file| file.try_clone().ok());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(errors.map_or_else(Stdio::null, Stdio::from));
    let mut child = match platform::spawn(command) {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!("failed to start {:?}: {error}", command.get_program());
            return Ok(Some(format!("it did not start: {error}")));
        }
    };
    let deadline = Instant::now() + TOOL_TIMEOUT;
    let mut pause = Duration::from_micros(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(None),
            Ok(Some(status)) => {
                let last_words = said.as_mut().and_then(|file| last_words(file).ok());
                return Ok(Some(format!(
                    "{status}. {}",
                    last_words.unwrap_or_default()
                )));
            }
            Ok(None) => {}
            Err(error) => return Err(RunError::Other(error.into())),
        }
        let cancelled = cancel.is_cancelled();
        if cancelled || Instant::now() >= deadline {
            platform::stop(&mut child);
            return if cancelled {
                Err(RunError::Cancelled)
            } else {
                Ok(Some("it took too long".to_owned()))
            };
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(10));
    }
}
