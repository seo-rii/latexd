//! Builds one document until its auxiliary files settle.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};

use crate::{
    diagnostics::{Message, Severity, parse_transcript},
    mirror::{FileMap, Mirror, SourceFile},
    session::{
        Cancel, DraftRequest, EngineCommand, EngineSession, FinishedRun, Mark, ReadLog, RunError,
        SessionLimits,
    },
};

const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// A pass shorter than this is not worth publishing before the next one ends.
const MIN_DRAFT_PASS: Duration = Duration::from_millis(400);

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

impl BuildReport {
    pub fn has_errors(&self) -> bool {
        self.messages
            .iter()
            .any(|message| message.severity == Severity::Error)
    }
}

struct ToolState {
    request: blake3::Hash,
    outputs: Vec<Utf8PathBuf>,
    success: bool,
}

pub struct DocumentBuilder {
    config: DocumentConfig,
    mirror: Mirror,
    session: EngineSession,
    /// Last bibliography or index run by the file it was requested from.
    tools: BTreeMap<Utf8PathBuf, ToolState>,
    last: Option<(FinishedRun, BuildReport)>,
    /// What the last finished pass read, and its engine CPU time.
    finished: Option<(Arc<ReadLog>, Duration)>,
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
        };
        let mut session = EngineSession::start(mirror.root(), command, config.limits.clone())?;
        if let Some(epoch) = config.epoch {
            session = session.with_epoch(epoch);
        }
        Ok(Self {
            config,
            mirror,
            session,
            tools: BTreeMap::new(),
            last: None,
            finished: None,
        })
    }

    pub fn config(&self) -> &DocumentConfig {
        &self.config
    }

    pub fn workspace(&self) -> &Utf8Path {
        self.mirror.root()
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
        mut deliver: Option<&mut dyn FnMut(Utf8PathBuf)>,
        cancel: &Cancel,
    ) -> Result<BuildReport, RunError> {
        let before = self.mirror.files().clone();
        let changed = self.mirror.sync(sources)?;
        self.session.note_changes(&changed, self.mirror.files());
        self.session.check_installed_files();
        let mark = first_edit(&before, self.mirror.files(), &changed);
        let (mut passes, mut tools) = (Vec::new(), Vec::new());
        let mut edited = changed.clone();
        // Other engines need another program to turn their output into a PDF.
        if !matches!(
            self.config.engine,
            EngineKind::PdfLatex | EngineKind::LuaLatex
        ) {
            deliver = None;
        }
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
        let expected = self.finished.as_ref().map(|(_, total)| *total);
        edited.retain(|path| {
            self.finished
                .as_ref()
                .is_some_and(|(log, _)| log.probed(path))
        });
        let mut converged = false;
        let mut retried = false;
        let mut last_run = None;
        while passes.len() < self.config.max_passes {
            // Later passes repeat the same pages with better references.
            let drafts = deliver
                .as_deref_mut()
                .filter(|_| passes.is_empty())
                .map(|deliver| DraftRequest {
                    pdf: self.job_file("pdf"),
                    edits: edit_ends(&before, self.mirror.files(), &edited),
                    expected,
                    deliver,
                });
            let run = match self
                .session
                .run(self.mirror.files(), mark.as_ref(), drafts, cancel)
            {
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
            updated.extend(self.run_tools(&run, &mut tools, cancel)?);
            updated.extend(self.drop_stale_outputs(&run)?);
            self.session.note_changes(&updated, self.mirror.files());
            converged = run.log.mismatches(self.mirror.files()).is_empty();
            let produced = run
                .written
                .contains(&self.job_file(self.config.engine.output_extension()));
            self.finished = Some((run.log.clone(), run.total));
            let slow = run.total.saturating_sub(run.resumed_at) >= MIN_DRAFT_PASS;
            last_run = Some(run);
            if converged || !produced {
                break;
            }
            if slow
                && passes.len() < self.config.max_passes
                && let Some(deliver) = &mut deliver
                && let Some(draft) = self.session.keep_draft(&self.job_file("pdf"))
            {
                deliver(draft);
            }
        }
        let run = last_run.context("the document was never executed")?;
        let report = self.report(&run, passes, tools, converged, cancel)?;
        self.last = converged.then(|| (run, report.clone()));
        Ok(report)
    }

    /// Presentation outputs are never read back, and hashing them is not free.
    fn is_presentation(&self, path: &Utf8Path) -> bool {
        ["pdf", "log", "synctex", "xdv", "dvi", "fls"]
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
            paths.extend(
                run.log
                    .unknown_files(self.mirror.files())
                    .into_iter()
                    .filter(|path| {
                        !self.is_presentation(path) && self.mirror.root().join(path).is_file()
                    }),
            );
        }
        self.mirror.absorb(paths.iter().map(Utf8PathBuf::as_path))
    }

    fn drop_stale_outputs(&mut self, run: &FinishedRun) -> Result<BTreeSet<Utf8PathBuf>> {
        let mut keep = run.written.clone();
        keep.extend(
            self.tools
                .values()
                .flat_map(|state| state.outputs.iter().cloned()),
        );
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
            if !useful && previous.iter().any(|(_, version)| version.is_some()) {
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
                if !run.log.probed(&result) || version.bytes.as_ref()?.is_empty() {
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

    fn report(
        &self,
        run: &FinishedRun,
        passes: Vec<PassReport>,
        mut tools: Vec<ToolReport>,
        converged: bool,
        cancel: &Cancel,
    ) -> Result<BuildReport, RunError> {
        let root = self.mirror.root();
        let native = self.job_file(self.config.engine.output_extension());
        let mut pdf = None;
        if run.written.contains(&native) {
            for (program, args) in self.converters() {
                let start = Instant::now();
                let success = run_command(
                    Command::new(program)
                        .args(args)
                        .env("SOURCE_DATE_EPOCH", self.session.epoch().to_string())
                        .current_dir(root.join(&self.config.directory)),
                    cancel,
                )?;
                tools.push(ToolReport {
                    program: program.to_owned(),
                    wall_ms: start.elapsed().as_secs_f64() * 1e3,
                    success,
                });
                if !success {
                    return Err(RunError::Other(anyhow::anyhow!(
                        "`{program}` could not convert the engine output to PDF"
                    )));
                }
            }
            pdf = Some(root.join(self.job_file("pdf")));
        }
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
        Ok(BuildReport {
            pdf,
            synctex: synctex.exists().then_some(synctex),
            messages,
            inputs,
            installed_inputs: run.log.system_inputs().map(Utf8Path::to_owned).collect(),
            passes,
            tools,
            converged,
            unchanged: false,
        })
    }

    fn converters(&self) -> Vec<(&'static str, Vec<String>)> {
        let stem = self.config.toplevel.file_stem().unwrap_or("texput");
        let file = |extension: &str| format!("{stem}.{extension}");
        match self.config.engine {
            EngineKind::PdfLatex | EngineKind::LuaLatex => Vec::new(),
            EngineKind::XeLatex => vec![(
                "xdvipdfmx",
                vec!["-q".into(), "-o".into(), file("pdf"), file("xdv")],
            )],
            EngineKind::LatexDvips => vec![
                (
                    "dvips",
                    vec!["-q".into(), "-o".into(), file("ps"), file("dvi")],
                ),
                ("ps2pdf", vec![file("ps"), file("pdf")]),
            ],
        }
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
    run_command(&mut command, cancel)
}

/// Runs a helper. A missing or failing helper is reported, not fatal.
fn run_command(command: &mut Command, cancel: &Cancel) -> Result<bool, RunError> {
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!("failed to start {:?}: {error}", command.get_program());
            return Ok(false);
        }
    };
    let deadline = Instant::now() + TOOL_TIMEOUT;
    let mut pause = Duration::from_micros(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {}
            Err(error) => return Err(RunError::Other(error.into())),
        }
        let cancelled = cancel.is_cancelled();
        if cancelled || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return if cancelled {
                Err(RunError::Cancelled)
            } else {
                Ok(false)
            };
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(10));
    }
}
