//! Runs of an engine and their checkpoints.

#[cfg(unix)]
use std::{
    collections::VecDeque,
    io::{self, Read},
    net::Shutdown,
    thread::JoinHandle,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};

#[cfg(unix)]
use crate::platform::{Listener, Stream};
#[cfg(portable_checkpoints)]
use crate::portable;
use crate::{
    handles::{Draft, Frozen, Running},
    mirror::{FileMap, FileVersion},
    platform,
};

#[cfg(native_checkpoints)]
const SHIM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/forkserver.so"));

#[cfg(unix)]
const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

const RUNTIME_PREFIX: &str = "latexd-engine-";

/// Whether this build can checkpoint an installed engine by copying its process.
pub const fn checkpoints_supported() -> bool {
    cfg!(native_checkpoints)
}

/// Whether runs of `program` leave checkpoints. An engine that is still being prepared is waited
/// for; otherwise the first runs do without them.
pub fn wait_for_checkpoints(program: &Utf8Path) -> bool {
    #[cfg(portable_checkpoints)]
    if !checkpoints_supported() {
        return portable::Preparation::of(program).is_some_and(|preparation| preparation.wait());
    }
    let _ = program;
    checkpoints_supported()
}

/// The current time as engines should see it. They print `SOURCE_DATE_EPOCH` as
/// UTC, so the local offset is included to make `\today` the user's date.
pub fn local_epoch() -> u64 {
    platform::local_seconds(SystemTime::now())
}

/// Cooperative cancellation of a running build.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone)]
pub struct EngineCommand {
    pub program: Utf8PathBuf,
    pub args: Vec<String>,
    /// Working directory relative to the project root.
    pub directory: Utf8PathBuf,
    /// Recorder output, used only when checkpoints are unavailable.
    pub recorder: Utf8PathBuf,
}

#[derive(Debug, Clone)]
pub struct SessionLimits {
    /// Checkpoints kept alive across builds.
    pub checkpoints: usize,
    /// Memory that they may take together.
    pub checkpoint_bytes: u64,
    /// Wall-clock budget of one engine run.
    pub run_timeout: Duration,
    /// Minimum engine CPU time between checkpoints.
    pub checkpoint_interval: Duration,
    pub use_checkpoints: bool,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            checkpoints: 24,
            checkpoint_bytes: platform::main_memory()
                .map_or(512 << 20, |memory| (memory / 8).min(1 << 30)),
            run_timeout: Duration::from_secs(120),
            checkpoint_interval: Duration::from_millis(30),
            use_checkpoints: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Observation {
    /// A prefix of the file was delivered to the engine.
    Prefix(usize),
    /// Content and length are known to the engine.
    Whole,
    Present,
    Absent,
    /// An installed file identified by size and modification time.
    System(u64, u64),
}

#[derive(Debug, Clone)]
struct Dependency {
    observed: Observation,
    version: Option<FileVersion>,
}

/// Everything a point in the execution has learned about the file system.
#[derive(Debug, Clone, Default)]
pub struct ReadLog {
    entries: HashMap<Utf8PathBuf, Dependency>,
    /// The files that existed when the run started. Only known if the log does
    /// not tell which files the engine missed.
    existing: Option<Arc<FileMap>>,
}

impl ReadLog {
    fn parse<'a>(mut fields: impl Iterator<Item = &'a str>, inputs: &FileMap) -> Result<Self> {
        let count: usize = fields.next().context("missing log length")?.parse()?;
        let mut entries = HashMap::with_capacity(count.min(1 << 20));
        for _ in 0..count {
            let field = fields.next().context("truncated read log")?;
            let kind = field.chars().next().context("empty read log entry")?;
            let mut parts = field[kind.len_utf8()..].splitn(3, ':');
            let consumed: u64 = parts.next().context("missing length")?.parse()?;
            let stamp: u64 = parts.next().context("missing stamp")?.parse()?;
            let path = Utf8PathBuf::from(parts.next().context("missing path")?);
            let observed = match kind {
                'P' => Observation::Prefix(consumed as usize),
                'A' => Observation::Whole,
                'N' => Observation::Absent,
                'E' => Observation::Present,
                'S' => Observation::System(consumed, stamp),
                other => bail!("unknown read log entry `{other}`"),
            };
            let version = inputs.get(&path).cloned();
            entries.insert(path, Dependency { observed, version });
        }
        Ok(Self {
            entries,
            existing: None,
        })
    }

    /// Whether `path` would look the same to this execution prefix now.
    fn holds(&self, path: &Utf8Path, files: &FileMap) -> bool {
        let Some(dependency) = self.entries.get(path) else {
            return true;
        };
        let current = files.get(path);
        match dependency.observed {
            Observation::Prefix(consumed) => match (&dependency.version, current) {
                (Some(old), Some(new)) => old.shares_prefix(new, consumed),
                _ => false,
            },
            Observation::Whole => match (&dependency.version, current) {
                (Some(old), Some(new)) => old == new,
                _ => false,
            },
            // Directories are probed too, and are not part of the file map.
            Observation::Present => dependency.version.is_none() || current.is_some(),
            Observation::Absent => current.is_none(),
            Observation::System(size, stamp) => system_stamp(path) == Some((size, stamp)),
        }
    }

    pub fn mismatches(&self, files: &FileMap) -> Vec<Utf8PathBuf> {
        // Any new file may be one that the engine has looked for.
        let appeared = self.existing.iter().flat_map(|existing| {
            files.keys().filter(|path| {
                !existing.contains_key(*path) && !matches!(path.extension(), Some("blg" | "ilg"))
            })
        });
        self.entries
            .keys()
            .filter(|path| !path.is_absolute() && !self.holds(path, files))
            .chain(appeared)
            .cloned()
            .collect()
    }

    /// Whether every installed file is still the one that was read.
    pub fn installed_files_hold(&self, files: &FileMap) -> bool {
        self.entries
            .iter()
            .filter(|(_, dependency)| matches!(dependency.observed, Observation::System(..)))
            .all(|(path, _)| self.holds(path, files))
    }

    /// Project files whose content was read, relative to the project root.
    pub fn project_inputs(&self) -> impl Iterator<Item = &Utf8Path> {
        self.entries.iter().filter_map(|(path, dependency)| {
            matches!(
                dependency.observed,
                Observation::Prefix(_) | Observation::Whole
            )
            .then_some(path.as_path())
            .filter(|path| !path.is_absolute())
        })
    }

    /// Installed files that were opened, as absolute paths.
    pub fn system_inputs(&self) -> impl Iterator<Item = &Utf8Path> {
        self.entries
            .keys()
            .map(Utf8PathBuf::as_path)
            .filter(|path| path.is_absolute())
    }

    pub fn probed(&self, path: &Utf8Path) -> bool {
        self.entries.contains_key(path)
    }

    /// Whether the first `end` bytes of `path` were read.
    fn reached(&self, path: &Utf8Path, end: usize) -> bool {
        self.entries
            .get(path)
            .is_some_and(|dependency| match dependency.observed {
                Observation::Prefix(consumed) => consumed >= end,
                Observation::Whole => true,
                _ => false,
            })
    }

    /// Files a subprocess created next to the document during this run.
    pub fn unknown_files(&self, files: &FileMap) -> Vec<Utf8PathBuf> {
        self.entries
            .iter()
            .filter(|(path, dependency)| {
                !path.is_absolute()
                    && !files.contains_key(*path)
                    && !matches!(dependency.observed, Observation::Present)
            })
            .map(|(path, _)| path.clone())
            .collect()
    }
}

fn system_stamp(path: &Utf8Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    Some((metadata.len(), modified.as_nanos() as u64))
}

struct Checkpoint {
    engine: Frozen,
    /// Set when it had to make room.
    ended: Arc<AtomicBool>,
    /// Engine CPU time needed to reach this point from a cold start.
    cost: Duration,
    /// Pages finished before this point.
    pages: u64,
    log: ReadLog,
    mismatched: HashSet<Utf8PathBuf>,
    last_used: u64,
    /// Runs that continued from here.
    uses: u32,
}

pub enum Event {
    /// A process runs, and can be stopped from now on.
    Started {
        run: u64,
        engine: Running,
    },
    Checkpoint {
        run: u64,
        engine: Frozen,
        cost: Duration,
        pages: u64,
        /// What the run has read, after six other fields.
        fields: Vec<u8>,
    },
    Finished {
        run: u64,
        fields: Vec<u8>,
    },
    Closed {
        run: u64,
    },
    /// The run needs another program, which this kind of engine cannot start.
    #[cfg(portable_checkpoints)]
    ProgramNeeded {
        run: u64,
    },
    /// The PDF of a draft whose engine needs a converter.
    Converted {
        run: u64,
        pdf: Option<Utf8PathBuf>,
    },
}

#[derive(Debug, Clone)]
pub struct FinishedRun {
    pub status: i32,
    /// Files present when the engine exited, and files it removed.
    pub written: BTreeSet<Utf8PathBuf>,
    pub removed: BTreeSet<Utf8PathBuf>,
    /// The engine launched helper programs, which may have created files.
    pub subprocesses: bool,
    pub log: Arc<ReadLog>,
    /// Engine CPU time skipped by resuming a checkpoint.
    pub resumed_at: Duration,
    /// Engine CPU time a cold start would have needed.
    pub total: Duration,
    pub wall: Duration,
}

#[derive(Debug)]
pub enum RunError {
    Cancelled,
    TimedOut,
    /// The engine died without completing its exit protocol.
    Crashed(String),
    /// The engine cannot start a program that the document needs.
    ProgramNeeded,
    Other(anyhow::Error),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(formatter, "the engine run was superseded"),
            Self::TimedOut => write!(formatter, "the engine run exceeded its time budget"),
            Self::Crashed(detail) => write!(formatter, "the engine stopped unexpectedly: {detail}"),
            Self::ProgramNeeded => write!(formatter, "the engine cannot start another program"),
            Self::Other(error) => write!(formatter, "{error:#}"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<anyhow::Error> for RunError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

/// A position to checkpoint at, normally the first edited byte, so that the
/// next edit nearby resumes immediately before it.
#[derive(Debug, Clone)]
pub struct Mark {
    pub path: Utf8PathBuf,
    pub offset: usize,
}

/// Text that ends a document at any point between two input lines. Pages that
/// are not full yet are dropped; the others were already shipped out. TikZ then
/// writes the resources that all pages refer to. The other hooks for the end of a
/// document do not matter here, and some classes read ahead in `\enddocument`
/// from there. Open groups and boxes have to be closed first, and unbalanced
/// closing commands are only reported.
const DRAFT_ENDING: &str = "\\global\\output{\\setbox0\\box255 \\deadcycles0 }\n\
    \\ifcsname pgfutil@everybye\\endcsname\\the\\csname pgfutil@everybye\\endcsname\\fi\n\
    \\csname @@end\\endcsname\n\
    \\endgroup\\egroup\\csname @@end\\endcsname\n\
    \\endgroup\\egroup\\endgroup\\egroup\\csname @@end\\endcsname\n\
    \\endgroup\\egroup\\endgroup\\egroup\\endgroup\\egroup\\csname @@end\\endcsname\n";

/// Directory of the compressed images that engines keep for later runs.
const PACKED: &str = "packed";
const PACKED_BYTES: u64 = 256 << 20;

/// So often in sequence a document may need programs before the installed engine does all runs.
#[cfg(portable_checkpoints)]
const MAX_REFUSED: u32 = 3;

/// A draft run only writes the pages it inherits.
const DRAFT_TIMEOUT: Duration = Duration::from_secs(10);

/// Turns the output of an engine into a PDF next to it.
pub type Converter = Arc<dyn Fn(&Utf8Path, &Cancel) -> Result<(), RunError> + Send + Sync>;

/// How long a run takes at least before pages are shown that nobody waits for.
pub const MIN_DRAFT_DELAY: Duration = Duration::from_millis(400);

/// Asks a run for its first pages while it is still working on later ones.
pub struct DraftRequest<'a> {
    /// The document that the engine writes, relative to the project root.
    pub output: Utf8PathBuf,
    /// Needed if that is not a PDF.
    pub converter: Option<Converter>,
    /// Edited files and the ends of their edited ranges. No draft is made before
    /// all of them have been read.
    pub edits: Vec<(Utf8PathBuf, usize)>,
    /// Engine CPU time from the start of the run to the first draft.
    pub delay: Duration,
    /// Engine CPU time of a complete run, if known.
    pub expected: Option<Duration>,
    /// Receives the path of each draft, which it owns.
    pub deliver: &'a mut dyn FnMut(Utf8PathBuf),
}

/// Decides when a draft is worth its cost, and tracks the one being made.
struct Drafts<'a> {
    request: DraftRequest<'a>,
    /// Pages finished when the run last reported before it had read all edits.
    before_edits: u64,
    /// Page count that the next draft has to exceed, once all edits are read.
    pages: Option<u64>,
    /// Engine CPU time before which no draft is made.
    not_before: Duration,
    active: Option<ActiveDraft>,
}

struct ActiveDraft {
    run: u64,
    path: Utf8PathBuf,
    deadline: Instant,
    process: Option<Running>,
    /// Stops the conversion.
    cancel: Cancel,
}

impl<'a> Drafts<'a> {
    /// Documents that finish sooner are published only once.
    const MIN_DELAY: Duration = MIN_DRAFT_DELAY;

    /// Later pages of a long run appear at least this often, if there are any.
    const MAX_DELAY: Duration = Duration::from_secs(1);

    fn new(request: DraftRequest<'a>, resumed_at: Duration, resumed_pages: u64) -> Self {
        Self {
            not_before: resumed_at + request.delay,
            request,
            before_edits: resumed_pages,
            pages: None,
            active: None,
        }
    }

    /// Whether a run that reached this point should branch off a draft.
    fn wants(&mut self, cost: Duration, pages: u64, log: &ReadLog) -> bool {
        let shown = match self.pages {
            Some(shown) => shown,
            None => {
                let before = std::mem::replace(&mut self.before_edits, pages);
                let reached = self
                    .request
                    .edits
                    .iter()
                    .all(|(path, end)| log.reached(path, *end));
                if !reached {
                    return false;
                }
                tracing::debug!(before, pages, ?cost, "read all edits");
                // The page being filled now is the last one that can contain the
                // edits, but those finished since the last report may do so too.
                self.pages = Some(pages);
                before
            }
        };
        pages > shown
            && self.active.is_none()
            && cost >= self.not_before
            && self.request.expected.is_none_or(|total| {
                // A run that is much longer than the last one can take any time.
                total >= cost + Self::MIN_DELAY || cost >= total + total / 2 + Self::MIN_DELAY
            })
    }

    /// Stops a draft that hangs, or that a finished run made pointless.
    fn stop(&mut self) {
        if let Some(draft) = self.active.take() {
            if let Some(process) = draft.process {
                process.stop();
            }
            // A conversion removes its own files.
            draft.cancel.cancel();
            let _ = fs::remove_file(&draft.path);
        }
    }
}

pub struct EngineSession {
    command: EngineCommand,
    limits: SessionLimits,
    root: Utf8PathBuf,
    epoch: u64,
    // Holds the socket and shim for as long as any engine process can need them.
    runtime: tempfile::TempDir,
    events: Receiver<Event>,
    sender: Sender<Event>,
    #[cfg(unix)]
    acceptor: Option<JoinHandle<()>>,
    closing: Arc<AtomicBool>,
    checkpoints: Vec<Checkpoint>,
    run_inputs: BTreeMap<u64, Arc<FileMap>>,
    /// The files the next run would see.
    current: Arc<FileMap>,
    system: HashMap<Utf8PathBuf, (u64, u64)>,
    next_run: u64,
    clock: u64,
    use_checkpoints: bool,
    #[cfg(unix)]
    measuring: Arc<AtomicBool>,
    #[cfg(portable_checkpoints)]
    portable: Option<Portable>,
}

/// An engine that runs inside this process, where processes cannot be copied.
#[cfg(portable_checkpoints)]
struct Portable {
    preparation: Arc<portable::Preparation>,
    images: PathBuf,
    /// Runs in sequence that needed another program.
    refused: u32,
}

impl EngineSession {
    pub fn start(root: &Utf8Path, command: EngineCommand, limits: SessionLimits) -> Result<Self> {
        #[cfg(unix)]
        remove_abandoned_runtimes(&std::env::temp_dir());
        let runtime = tempfile::Builder::new()
            .prefix(RUNTIME_PREFIX)
            .tempdir()
            .context("failed to create engine runtime directory")?;
        #[cfg(native_checkpoints)]
        fs::write(runtime.path().join("forkserver.so"), SHIM)?;
        fs::create_dir(runtime.path().join(PACKED))?;
        let (sender, events) = channel();
        let closing = Arc::new(AtomicBool::new(false));
        // The socket also marks the directory as being in use. It gets its name when
        // it accepts connections, because others remove a runtime that refuses them.
        #[cfg(unix)]
        let acceptor = {
            let starting = runtime.path().join("starting");
            let listener =
                Listener::bind(&starting).context("failed to create engine control socket")?;
            fs::rename(starting, runtime.path().join("socket"))?;
            let (closing, sender) = (closing.clone(), sender.clone());
            let accept = move || accept_engines(&listener, &sender, &closing);
            let thread = std::thread::Builder::new().name("latexd-engine-events".into());
            Some(thread.spawn(accept)?)
        };
        #[cfg(portable_checkpoints)]
        let portable = (limits.use_checkpoints && !checkpoints_supported())
            .then(|| portable::Preparation::of(&command.program))
            .flatten()
            .map(|preparation| Portable {
                preparation,
                images: runtime.path().join(PACKED),
                refused: 0,
            });
        Ok(Self {
            use_checkpoints: checkpoints_supported() && limits.use_checkpoints,
            command,
            limits,
            root: root.to_owned(),
            epoch: local_epoch(),
            runtime,
            events,
            sender,
            #[cfg(unix)]
            acceptor,
            closing,
            checkpoints: Vec::new(),
            run_inputs: BTreeMap::new(),
            current: Arc::default(),
            system: HashMap::new(),
            next_run: 1,
            clock: 0,
            #[cfg(unix)]
            measuring: Arc::default(),
            #[cfg(portable_checkpoints)]
            portable,
        })
    }

    /// The document date seen by the engine. Constant for the session, so that
    /// checkpoints and clean runs agree.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn with_epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }

    /// See [`wait_for_checkpoints`].
    pub fn wait_for_checkpoints(&self) -> bool {
        self.limits.use_checkpoints && wait_for_checkpoints(&self.command.program)
    }

    pub fn checkpoint_count(&self) -> usize {
        let alive = |checkpoint: &&Checkpoint| !checkpoint.ended.load(Ordering::Relaxed);
        self.checkpoints.iter().filter(alive).count()
    }

    /// Discards all checkpoints; the next run starts cold.
    pub fn reset(&mut self) {
        self.drain_events();
        self.checkpoints.clear();
    }

    /// Re-evaluates checkpoints after `changed` files were updated.
    pub fn note_changes<'a>(
        &mut self,
        changed: impl IntoIterator<Item = &'a Utf8PathBuf>,
        files: &Arc<FileMap>,
    ) {
        self.drain_events();
        self.current = files.clone();
        for path in changed {
            for checkpoint in &mut self.checkpoints {
                if checkpoint.log.holds(path, files) {
                    checkpoint.mismatched.remove(path);
                } else {
                    checkpoint.mismatched.insert(path.clone());
                }
            }
        }
    }

    /// Drops checkpoints that loaded an installed file which has since changed.
    pub fn check_installed_files(&mut self) {
        self.drain_events();
        let stale = self
            .system
            .iter()
            .filter(|(path, stamp)| system_stamp(path) != Some(**stamp))
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        for path in stale {
            self.checkpoints
                .retain(|checkpoint| !checkpoint.log.probed(&path));
            self.system.remove(&path);
        }
        #[cfg(portable_checkpoints)]
        if let Some(portable) = &mut self.portable
            && portable.preparation.is_outdated()
            && let Some(preparation) = portable::Preparation::of(&self.command.program)
        {
            portable.preparation = preparation;
        }
    }

    /// Runs the engine to completion against `files`, from the deepest valid
    /// checkpoint if there is one.
    pub fn run(
        &mut self,
        files: &Arc<FileMap>,
        mark: Option<&Mark>,
        drafts: Option<DraftRequest<'_>>,
        cancel: &Cancel,
    ) -> Result<FinishedRun, RunError> {
        self.current = files.clone();
        self.drain_events();
        let start = Instant::now();
        while let Some(index) = self.deepest_valid() {
            let run = self.begin_run(files);
            self.clock += 1;
            let checkpoint = &mut self.checkpoints[index];
            checkpoint.last_used = self.clock;
            checkpoint.uses += 1;
            let (cost, pages) = (checkpoint.cost, checkpoint.pages);
            let resumed = checkpoint.engine.resume(run, mark, None, &self.sender);
            let Ok(engine) = resumed else {
                self.checkpoints.remove(index);
                continue;
            };
            let mut drafts = drafts.map(|request| Drafts::new(request, cost, pages));
            let result = self.supervise(run, engine, None, cost, start, &mut drafts, cancel);
            return match result {
                Err(RunError::ProgramNeeded) => self.run_plain(files, start, cancel),
                result => result,
            };
        }
        #[cfg(portable_checkpoints)]
        if let Some(portable) = &self.portable
            && portable.refused < MAX_REFUSED
            && let Some(engine) = portable.preparation.engine()
        {
            let session = portable::Session {
                root: self.root.clone(),
                directory: self.command.directory.clone(),
                arguments: self
                    .command
                    .args
                    .iter()
                    .filter(|argument| *argument != "-recorder")
                    .cloned()
                    .collect(),
                epoch: self.epoch,
                images: Utf8PathBuf::from_path_buf(portable.images.clone())
                    .map_err(|_| anyhow::anyhow!("the temporary directory is not UTF-8"))?,
                interval: self.limits.checkpoint_interval,
            };
            let run = self.begin_run(files);
            let engine = portable::start_cold(&engine, session, run, &self.sender)
                .map_err(|error| RunError::Other(error.into()))?;
            let mut drafts = drafts.map(|request| Drafts::new(request, Duration::ZERO, 0));
            let result = self.supervise(
                run,
                Some(Running::Thread(engine)),
                None,
                Duration::ZERO,
                start,
                &mut drafts,
                cancel,
            );
            return match result {
                Err(RunError::ProgramNeeded) => self.run_plain(files, start, cancel),
                result => result,
            };
        }
        self.run_cold(files, start, drafts, cancel)
    }

    /// Lets the installed engine do a run in which it starts other programs.
    fn run_plain(
        &mut self,
        files: &Arc<FileMap>,
        start: Instant,
        cancel: &Cancel,
    ) -> Result<FinishedRun, RunError> {
        #[cfg(portable_checkpoints)]
        if let Some(portable) = &mut self.portable {
            portable.refused += 1;
            tracing::debug!(portable.refused, "the installed engine has to do this run");
        }
        self.run_cold(files, start, None, cancel)
    }

    /// Keeps an output of a finished pass, which the next one would replace.
    pub fn keep(&mut self, output: &Utf8Path) -> Option<Utf8PathBuf> {
        let extension = output.extension().unwrap_or_default();
        let path = self
            .runtime
            .path()
            .join(format!("kept-{}.{extension}", self.next_run));
        self.next_run += 1;
        let source = self.root.join(output);
        // Engines with the shim replace outputs by renaming.
        let kept = if self.use_checkpoints {
            fs::hard_link(&source, &path).or_else(|_| fs::copy(&source, &path).map(|_| ()))
        } else {
            fs::copy(&source, &path).map(|_| ())
        };
        kept.ok()?;
        Utf8PathBuf::from_path_buf(path).ok()
    }

    /// Lets a converter reuse compressed images, as the engines do.
    pub fn converter_environment(&self) -> Vec<(&'static str, PathBuf)> {
        let mut environment = vec![("SOURCE_DATE_EPOCH", self.epoch.to_string().into())];
        if self.use_checkpoints {
            environment.push(("LD_PRELOAD", self.runtime.path().join("forkserver.so")));
            environment.push(("LATEXD_SESSION_PACKED", self.runtime.path().join(PACKED)));
        }
        environment
    }

    /// Engine CPU time that the next run does not have to repeat.
    pub fn resumes_at(&self) -> Duration {
        self.deepest_valid()
            .map_or(Duration::ZERO, |index| self.checkpoints[index].cost)
    }

    fn deepest_valid(&self) -> Option<usize> {
        self.checkpoints
            .iter()
            .enumerate()
            .filter(|(_, checkpoint)| checkpoint.mismatched.is_empty())
            .max_by_key(|(_, checkpoint)| checkpoint.cost)
            .map(|(index, _)| index)
    }

    fn begin_run(&mut self, files: &Arc<FileMap>) -> u64 {
        let run = self.next_run;
        self.next_run += 1;
        self.run_inputs.insert(run, files.clone());
        while self.run_inputs.len() > 4 {
            self.run_inputs.pop_first();
        }
        run
    }

    fn run_cold(
        &mut self,
        files: &Arc<FileMap>,
        start: Instant,
        drafts: Option<DraftRequest<'_>>,
        cancel: &Cancel,
    ) -> Result<FinishedRun, RunError> {
        let run = self.begin_run(files);
        let mut command = Command::new(&self.command.program);
        command
            .args(&self.command.args)
            .current_dir(self.root.join(&self.command.directory))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("SOURCE_DATE_EPOCH", self.epoch.to_string())
            .env("FORCE_SOURCE_DATE", "1")
            .env("max_print_line", "10000")
            .env("error_line", "254")
            .env("half_error_line", "238");
        if self.use_checkpoints {
            command
                .env("LD_PRELOAD", self.runtime.path().join("forkserver.so"))
                .env("LATEXD_SESSION_SOCKET", self.runtime.path().join("socket"))
                .env("LATEXD_SESSION_ROOT", &self.root)
                .env("LATEXD_SESSION_PACKED", self.runtime.path().join(PACKED))
                .env("LATEXD_SESSION_RUN", run.to_string())
                .env(
                    "LATEXD_SESSION_INTERVAL",
                    self.limits.checkpoint_interval.as_secs_f64().to_string(),
                );
        }
        let child = command.spawn().map_err(|error| {
            RunError::Other(
                anyhow::Error::new(error)
                    .context(format!("failed to start engine {}", self.command.program)),
            )
        })?;
        if !self.use_checkpoints {
            return self.wait_plain(child, files, start, cancel);
        }
        let mut drafts = drafts.map(|request| Drafts::new(request, Duration::ZERO, 0));
        self.supervise(
            run,
            None,
            Some(child),
            Duration::ZERO,
            start,
            &mut drafts,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn supervise(
        &mut self,
        run: u64,
        mut engine: Option<Running>,
        mut root: Option<Child>,
        resumed_at: Duration,
        start: Instant,
        drafts: &mut Option<Drafts<'_>>,
        cancel: &Cancel,
    ) -> Result<FinishedRun, RunError> {
        let deadline = Instant::now() + self.limits.run_timeout;
        // A resumed process connects by itself; one that never does has failed.
        let connect_deadline = Instant::now() + Duration::from_secs(10);
        let result = loop {
            let now = Instant::now();
            // Before it connects, a resumed process could not be stopped, and would then read
            // the files of a later revision.
            let reachable = engine.is_some() || root.is_some() || now >= connect_deadline;
            if cancel.is_cancelled() && reachable {
                break Err(RunError::Cancelled);
            }
            if now >= deadline {
                break Err(RunError::TimedOut);
            }
            let event = match self.events.recv_timeout(Duration::from_millis(20)) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(drafts) = drafts
                        && drafts
                            .active
                            .as_ref()
                            .is_some_and(|draft| now >= draft.deadline)
                    {
                        drafts.stop();
                    }
                    if engine.is_none() {
                        if let Some(child) = &mut root
                            && let Ok(Some(status)) = child.try_wait()
                        {
                            break Err(RunError::Crashed(format!(
                                "it exited before connecting ({status}); \
                                 the engine may be statically linked"
                            )));
                        }
                        if now >= connect_deadline {
                            break Err(RunError::Crashed("it never connected".into()));
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(RunError::Crashed("the control channel closed".into()));
                }
            };
            let draft = drafts.as_mut().and_then(|drafts| drafts.active.as_mut());
            match event {
                Event::Started {
                    run: started,
                    engine: process,
                } => {
                    if started == run {
                        engine = Some(process);
                    } else if let Some(draft) = draft.filter(|draft| draft.run == started) {
                        draft.process = Some(process);
                    } else {
                        // A run that was abandoned before it connected.
                        process.stop();
                    }
                }
                Event::Finished {
                    run: finished,
                    fields,
                } if finished == run => {
                    #[cfg(portable_checkpoints)]
                    if let Some(portable) = &mut self.portable {
                        portable.refused = 0;
                    }
                    break self
                        .parse_finished(run, &fields, resumed_at, start)
                        .map_err(RunError::Other);
                }
                Event::Closed { run: closed } if closed == run => {
                    break Err(RunError::Crashed("its control connection closed".into()));
                }
                #[cfg(portable_checkpoints)]
                Event::ProgramNeeded { run: ended } => {
                    if ended == run {
                        break Err(RunError::ProgramNeeded);
                    }
                    if let Some(drafts) = drafts {
                        drafts.active.take_if(|draft| draft.run == ended);
                    }
                }
                Event::Finished { run: ended, .. } | Event::Closed { run: ended } => {
                    if let Some(drafts) = drafts
                        && let Some(draft) = drafts.active.take_if(|draft| draft.run == ended)
                    {
                        // The engine writes no document after a fatal error.
                        let usable = draft.path.is_file();
                        tracing::debug!(usable, "a draft run ended");
                        if usable {
                            match &drafts.request.converter {
                                None => (drafts.request.deliver)(draft.path),
                                Some(converter) => {
                                    convert_draft(converter, &draft, &self.sender);
                                    drafts.active = Some(ActiveDraft {
                                        process: None,
                                        ..draft
                                    });
                                }
                            }
                        }
                    }
                }
                Event::Converted { run: ended, pdf } => {
                    if let Some(drafts) = drafts
                        && drafts.active.take_if(|draft| draft.run == ended).is_some()
                    {
                        if let Some(pdf) = pdf {
                            (drafts.request.deliver)(pdf);
                        }
                    } else if let Some(pdf) = pdf {
                        let _ = fs::remove_file(pdf);
                    }
                }
                Event::Checkpoint {
                    run: source,
                    engine,
                    cost,
                    pages,
                    fields,
                } => {
                    let registered = self.register(source, engine, cost, pages, &fields);
                    if registered
                        && source == run
                        && let Some(drafts) = drafts
                        && let Some(checkpoint) = self.checkpoints.last_mut()
                        && checkpoint.engine.can_end()
                        && drafts.wants(cost, pages, &checkpoint.log)
                    {
                        let draft = self.next_run;
                        self.next_run += 1;
                        let output = &drafts.request.output;
                        let extension = output.extension().unwrap_or_default();
                        let path = Utf8PathBuf::from_path_buf(
                            self.runtime
                                .path()
                                .join(format!("draft-{draft}.{extension}")),
                        );
                        if let Ok(path) = path
                            && let Ok(process) = checkpoint.engine.resume(
                                draft,
                                None,
                                Some(Draft {
                                    ending: DRAFT_ENDING,
                                    output: output.clone(),
                                    target: path.clone(),
                                }),
                                &self.sender,
                            )
                        {
                            tracing::debug!(pages, ?cost, "started a draft run");
                            // Each draft shows about twice the progress of the last,
                            // unless that one may not have shown the edits yet.
                            if drafts.pages.replace(pages) != Some(pages) {
                                let progress = cost.saturating_sub(resumed_at);
                                drafts.not_before = cost + progress.min(Drafts::MAX_DELAY);
                            }
                            drafts.active = Some(ActiveDraft {
                                run: draft,
                                path,
                                deadline: Instant::now() + DRAFT_TIMEOUT,
                                process,
                                cancel: Cancel::default(),
                            });
                        }
                    }
                    self.limit_growth();
                }
            }
        };
        if let Some(drafts) = drafts {
            drafts.stop();
        }
        if result.is_err()
            && let Some(engine) = engine
        {
            engine.stop();
        }
        if let Some(mut child) = root {
            if result.is_err() {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        self.enforce_limit();
        self.enforce_memory_limit();
        remove_least_recent(
            &self.runtime.path().join(PACKED),
            PACKED_BYTES,
            fs::Metadata::modified,
        );
        result
    }

    fn parse_finished(
        &mut self,
        run: u64,
        bytes: &[u8],
        resumed_at: Duration,
        start: Instant,
    ) -> Result<FinishedRun> {
        let text = String::from_utf8_lossy(bytes);
        let mut fields = text.split('\0').skip(1);
        let status = fields.next().context("missing exit status")?.parse()?;
        let total = Duration::from_micros(fields.next().context("missing CPU time")?.parse()?);
        let subprocesses = fields.next().context("missing subprocess count")? != "0";
        let count: usize = fields.next().context("missing output count")?.parse()?;
        let (mut written, mut removed) = (BTreeSet::new(), BTreeSet::new());
        for _ in 0..count {
            let field = fields.next().context("truncated output list")?;
            // Font caches and the like are written outside the project.
            if let Some(path) = field.strip_prefix('+') {
                written.insert(Utf8PathBuf::from(path));
            } else if let Some(path) = field.strip_prefix('-') {
                removed.insert(Utf8PathBuf::from(path));
            }
        }
        written.retain(|path| !path.is_absolute());
        removed.retain(|path| !path.is_absolute());
        let inputs = self.run_inputs.get(&run).cloned().unwrap_or_default();
        let log = ReadLog::parse(fields, &inputs)?;
        self.remember_installed_files(&log);
        Ok(FinishedRun {
            status,
            written,
            removed,
            subprocesses,
            log: Arc::new(log),
            resumed_at,
            total,
            wall: start.elapsed(),
        })
    }

    fn remember_installed_files(&mut self, log: &ReadLog) {
        for (path, dependency) in &log.entries {
            if let Observation::System(size, stamp) = dependency.observed
                && !self.system.contains_key(path)
            {
                self.system.insert(path.clone(), (size, stamp));
            }
        }
    }

    /// Whether the checkpoint can be used; it is then the last one.
    fn register(
        &mut self,
        run: u64,
        engine: Frozen,
        cost: Duration,
        pages: u64,
        bytes: &[u8],
    ) -> bool {
        let Some(inputs) = self.run_inputs.get(&run).cloned() else {
            return false; // Dropping it ends its process.
        };
        let text = String::from_utf8_lossy(bytes);
        match ReadLog::parse(text.split('\0').skip(6), &inputs) {
            Ok(log) => {
                self.remember_installed_files(&log);
                self.clock += 1;
                // Registration can lose the race against the end of its run.
                let mismatched = if Arc::ptr_eq(&inputs, &self.current) {
                    HashSet::new()
                } else {
                    log.mismatches(&self.current).into_iter().collect()
                };
                self.checkpoints.push(Checkpoint {
                    engine,
                    ended: Arc::default(),
                    cost,
                    pages,
                    log,
                    mismatched,
                    last_used: self.clock,
                    uses: 0,
                });
                true
            }
            Err(error) => {
                tracing::warn!("ignoring malformed engine checkpoint: {error:#}");
                false
            }
        }
    }

    fn drain_events(&mut self) {
        self.checkpoints
            .retain(|checkpoint| !checkpoint.ended.load(Ordering::Relaxed));
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Checkpoint {
                    run,
                    engine,
                    cost,
                    fields,
                    pages,
                } => {
                    self.register(run, engine, cost, pages, &fields);
                    self.limit_growth();
                }
                Event::Started { engine, .. } => engine.stop(),
                #[cfg(portable_checkpoints)]
                Event::ProgramNeeded { .. } => {}
                Event::Converted { pdf: Some(pdf), .. } => {
                    let _ = fs::remove_file(pdf);
                }
                Event::Finished { .. } | Event::Closed { .. } | Event::Converted { .. } => {}
            }
        }
    }

    /// Makes room while a run goes on. The rest is done when it ends.
    fn limit_growth(&mut self) {
        if self.checkpoints.len() > self.limits.checkpoints * 2 {
            self.enforce_limit();
        }
        #[cfg(portable_checkpoints)]
        self.release_memory();
    }

    /// Keeps a spread of checkpoints within the limit on their number.
    fn enforce_limit(&mut self) {
        let excess = self
            .checkpoints
            .len()
            .saturating_sub(self.limits.checkpoints);
        if excess == 0 {
            return;
        }
        let victims = self.eviction_order().into_iter().take(excess);
        let victims = victims.collect::<HashSet<_>>();
        let mut index = 0;
        self.checkpoints.retain(|_| {
            index += 1;
            !victims.contains(&(index - 1))
        });
    }

    fn eviction_order(&self) -> Vec<usize> {
        let standings = self.checkpoints.iter().map(|checkpoint| Standing {
            cost: checkpoint.cost,
            last_used: checkpoint.last_used,
            uses: checkpoint.uses,
            stale: !checkpoint.mismatched.is_empty(),
        });
        eviction_order(
            &standings.collect::<Vec<_>>(),
            self.clock,
            self.limits.checkpoints,
        )
    }

    /// Ends checkpoints until the others fit into the memory limit.
    fn enforce_memory_limit(&mut self) {
        #[cfg(portable_checkpoints)]
        self.release_memory();
        #[cfg(unix)]
        self.end_processes();
    }

    #[cfg(portable_checkpoints)]
    fn release_memory(&mut self) {
        let memory = |checkpoint: &Checkpoint| match &checkpoint.engine {
            Frozen::Memory(memory) => Some(memory.memory()),
            _ => None,
        };
        let mut total = self
            .checkpoints
            .iter()
            .filter_map(memory)
            .map(|(shared, _)| shared)
            .sum::<u64>();
        if total <= self.limits.checkpoint_bytes {
            return;
        }
        let order = self.eviction_order();
        // The last one always stays.
        let mut victims = HashSet::new();
        let mut candidates = order.into_iter();
        while total > self.limits.checkpoint_bytes
            && candidates.len() > 1
            && let Some(index) = candidates.next()
        {
            // What the others share with it stays.
            let Some((_, private)) = memory(&self.checkpoints[index]) else {
                continue;
            };
            total = total.saturating_sub(private);
            victims.insert(index);
            // The next one may now be alone with something that both had.
            self.checkpoints[index].engine = Frozen::Gone;
        }
        let mut index = 0;
        self.checkpoints.retain(|_| {
            index += 1;
            !victims.contains(&(index - 1))
        });
    }

    /// Adding up the memory of processes takes a while, so the finished build does not wait
    /// for it.
    #[cfg(unix)]
    fn end_processes(&mut self) {
        if self.measuring.swap(true, Ordering::Relaxed) {
            return;
        }
        let candidates = self
            .eviction_order()
            .into_iter()
            .filter_map(|index| {
                let checkpoint = &self.checkpoints[index];
                match &checkpoint.engine {
                    Frozen::Process { pid, stream } => {
                        Some((*pid, stream.try_clone().ok()?, checkpoint.ended.clone()))
                    }
                    #[cfg(portable_checkpoints)]
                    _ => None,
                }
            })
            .collect();
        let (limit, measuring) = (self.limits.checkpoint_bytes, self.measuring.clone());
        std::thread::spawn(move || {
            end_until_they_fit(candidates, limit);
            measuring.store(false, Ordering::Relaxed);
        });
    }

    /// Fallback without checkpoints: a recorded run on the plain file system.
    fn wait_plain(
        &mut self,
        mut child: Child,
        files: &Arc<FileMap>,
        start: Instant,
        cancel: &Cancel,
    ) -> Result<FinishedRun, RunError> {
        let deadline = start + self.limits.run_timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => return Err(RunError::Other(error.into())),
            }
            let failure = if cancel.is_cancelled() {
                Some(RunError::Cancelled)
            } else if Instant::now() >= deadline {
                Some(RunError::TimedOut)
            } else {
                None
            };
            if let Some(failure) = failure {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failure);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let recorder = self.root.join(&self.command.recorder);
        let record = fs::read(&recorder)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|_| RunError::Crashed(format!("{status} without a recorder file")))?;
        let relative = |path: &str| {
            let joined = self.root.join(&self.command.directory).join(path);
            let mut normalized = Utf8PathBuf::new();
            for component in joined.components() {
                match component {
                    Utf8Component::ParentDir => {
                        normalized.pop();
                    }
                    Utf8Component::CurDir => {}
                    _ => normalized.push(component),
                }
            }
            normalized
                .strip_prefix(&self.root)
                .map(Utf8Path::to_owned)
                .unwrap_or(normalized)
        };
        let mut written = BTreeSet::from([self.command.recorder.clone()]);
        let mut entries = HashMap::new();
        for line in record.lines() {
            if let Some(path) = line.strip_prefix("OUTPUT ") {
                written.insert(relative(path));
            } else if let Some(path) = line.strip_prefix("INPUT ") {
                let path = relative(path);
                // Reading back an output of this run is not a dependency.
                if written.contains(&path) || entries.contains_key(&path) {
                    continue;
                }
                let observed = if path.is_absolute() {
                    match system_stamp(&path) {
                        Some((size, stamp)) => Observation::System(size, stamp),
                        None => continue,
                    }
                } else {
                    Observation::Whole
                };
                let version = files.get(&path).cloned();
                entries.insert(path, Dependency { observed, version });
            }
        }
        written.retain(|path| !path.is_absolute());
        let wall = start.elapsed();
        Ok(FinishedRun {
            status: status.code().unwrap_or(-1),
            written,
            removed: BTreeSet::new(),
            subprocesses: true,
            log: Arc::new(ReadLog {
                entries,
                existing: Some(files.clone()),
            }),
            resumed_at: Duration::ZERO,
            total: wall,
            wall,
        })
    }
}

impl Drop for EngineSession {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        // Closing a checkpoint's connection is its exit signal.
        self.checkpoints.clear();
        #[cfg(unix)]
        if let Some(acceptor) = self.acceptor.take()
            && Stream::connect(self.runtime.path().join("socket")).is_ok()
        {
            let _ = acceptor.join();
        }
        self.drain_events();
        self.checkpoints.clear();
    }
}

/// What decides how useful a checkpoint is.
struct Standing {
    cost: Duration,
    last_used: u64,
    uses: u32,
    /// The project has changed before it.
    stale: bool,
}

/// Sorts checkpoints so that the least useful ones come first: stale branches,
/// then whichever one saves the least time over its predecessor. Recently used
/// and recently created ones are near the cursor and count for more. So does the one
/// from which second passes start.
fn eviction_order(standings: &[Standing], newest: u64, limit: usize) -> Vec<usize> {
    let (mut order, mut current) =
        (0..standings.len()).partition::<Vec<_>, _>(|index| standings[*index].stale);
    order.sort_by_key(|index| standings[*index].last_used);
    current.sort_by_key(|index| standings[*index].cost);
    while !current.is_empty() {
        let value = |position: usize| {
            let standing = &standings[current[position]];
            let before = position
                .checked_sub(1)
                .map_or(Duration::ZERO, |previous| standings[current[previous]].cost);
            let gap = standing.cost.saturating_sub(before);
            let age = newest.saturating_sub(standing.last_used);
            gap.as_secs_f64() * f64::from(1 + standing.uses)
                / (1.0 + age as f64 / limit.max(1) as f64)
        };
        let least = (0..current.len())
            .min_by(|&left, &right| value(left).total_cmp(&value(right)))
            .unwrap_or(0);
        order.push(current.remove(least));
    }
    order
}

/// The last one always stays.
#[cfg(unix)]
fn end_until_they_fit(mut candidates: VecDeque<(i32, Stream, Arc<AtomicBool>)>, limit: u64) {
    loop {
        let sizes = candidates
            .iter()
            .map(|(pid, ..)| platform::memory(*pid).unwrap_or_default())
            .collect::<Vec<_>>();
        let mut total = sizes.iter().map(|(shared, _)| shared).sum::<u64>();
        if total <= limit || candidates.len() <= 1 {
            return;
        }
        // What the others share with it stays, so measure again after this round.
        for (_, private) in &sizes[..sizes.len() - 1] {
            if total <= limit {
                break;
            }
            if let Some((_, stream, ended)) = candidates.pop_front() {
                ended.store(true, Ordering::Relaxed);
                // A checkpoint exits when its connection ends.
                let _ = stream.shutdown(Shutdown::Both);
            }
            total = total.saturating_sub((*private).max(1));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Converts a finished draft next to the run that goes on.
fn convert_draft(converter: &Converter, draft: &ActiveDraft, events: &Sender<Event>) {
    let (converter, events) = (converter.clone(), events.clone());
    let (run, path, cancel) = (draft.run, draft.path.clone(), draft.cancel.clone());
    std::thread::spawn(move || {
        let result = converter(&path, &cancel);
        let pdf = path.with_extension("pdf");
        let _ = fs::remove_file(path);
        let usable = result.is_ok() && !cancel.is_cancelled();
        if !usable {
            let _ = fs::remove_file(&pdf);
        }
        let _ = events.send(Event::Converted {
            run,
            pdf: usable.then_some(pdf),
        });
    });
}

#[cfg(unix)]
fn read_frame(stream: &mut Stream) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(io::Error::other("oversized engine message"));
    }
    let mut frame = vec![0; length];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

/// Removes the files that were not used for longest, until the others fit.
pub fn remove_least_recent(
    directory: &Path,
    limit: u64,
    used: fn(&fs::Metadata) -> std::io::Result<SystemTime>,
) {
    let mut files = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((used(&metadata).ok()?, metadata.len(), entry.path()))
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| right.cmp(left));
    let mut total = 0;
    for (_, size, path) in files {
        total += size;
        if total > limit {
            let _ = fs::remove_file(path);
        }
    }
}

/// Removes the directories of sessions whose process was killed. Nothing listens
/// at their sockets any more, and their checkpoints exited when it died.
#[cfg(unix)]
fn remove_abandoned_runtimes(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(RUNTIME_PREFIX))
            && Stream::connect(entry.path().join("socket"))
                .is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused)
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(unix)]
fn accept_engines(listener: &Listener, events: &Sender<Event>, closing: &AtomicBool) {
    for stream in listener.incoming() {
        if closing.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let Ok(frame) = read_frame(&mut stream) else {
            continue;
        };
        let _ = stream.set_read_timeout(None);
        let number = |index: usize| {
            frame
                .split(|byte| *byte == 0)
                .nth(index)
                .and_then(|field| std::str::from_utf8(field).ok())
                .and_then(|field| field.parse::<u64>().ok())
                .unwrap_or_default()
        };
        let run = number(1);
        let event = if frame.starts_with(b"C\0") {
            Event::Checkpoint {
                run,
                engine: Frozen::Process {
                    pid: number(4) as i32,
                    stream,
                },
                cost: Duration::from_micros(number(3)),
                pages: number(5),
                fields: frame,
            }
        } else if frame.starts_with(b"R\0") {
            let Ok(mut reader) = stream.try_clone() else {
                continue;
            };
            let started = Event::Started {
                run,
                engine: Running::Process {
                    pid: number(2) as i32,
                    stream,
                },
            };
            if events.send(started).is_err() {
                return;
            }
            let events = events.clone();
            // One short-lived thread per run; it ends with the engine process.
            std::thread::spawn(move || {
                let _ = events.send(match read_frame(&mut reader) {
                    Ok(fields) => Event::Finished { run, fields },
                    Err(_) => Event::Closed { run },
                });
            });
            continue;
        } else {
            continue;
        };
        if events.send(event).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoints_that_save_little_go_first() {
        let standing = |cost, last_used, stale| Standing {
            cost: Duration::from_millis(cost),
            last_used,
            uses: 0,
            stale,
        };
        let standings = [
            standing(1000, 5, false),
            standing(1010, 5, false), // Next to the one before it.
            standing(2000, 4, true),
            standing(2000, 3, true),
            standing(3000, 5, false),
        ];
        assert_eq!(eviction_order(&standings, 5, 24), [3, 2, 1, 0, 4]);
        // After a neighbour is gone, the next one is worth more.
        let even = [100, 200, 300, 400].map(|cost| standing(cost, 1, false));
        let order = eviction_order(&even, 1, 24);
        assert!(order[0].abs_diff(order[1]) > 1, "{order:?}");
        // Later passes start from the first one again and again.
        let mut long = (1..=20)
            .map(|step| standing(step * 400, 60 + step, false))
            .collect::<Vec<_>>();
        long[0].last_used = 1;
        assert_eq!(eviction_order(&long, 80, 24)[0], 0);
        long[0].uses = 3;
        assert_ne!(eviction_order(&long, 80, 24)[0], 0);
    }

    #[test]
    fn files_that_were_used_last_are_kept() {
        let directory = tempfile::tempdir().unwrap();
        let start = SystemTime::now() - Duration::from_secs(60);
        for (name, age) in [("old", 0), ("new", 20), ("middle", 10)] {
            let path = directory.path().join(name);
            fs::write(&path, [0; 100]).unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(start + Duration::from_secs(age))
                .unwrap();
        }
        let exists = |name: &str| directory.path().join(name).exists();
        remove_least_recent(directory.path(), 300, fs::Metadata::modified);
        assert!(exists("old") && exists("middle") && exists("new"));
        remove_least_recent(directory.path(), 250, fs::Metadata::modified);
        assert!(!exists("old") && exists("middle") && exists("new"));
        remove_least_recent(directory.path(), 99, fs::Metadata::modified);
        assert!(!exists("middle") && !exists("new"));
    }

    #[cfg(unix)]
    #[test]
    fn sessions_that_start_together_keep_their_runtimes() {
        let start = || {
            let command = EngineCommand {
                program: "engine".into(),
                args: Vec::new(),
                directory: Utf8PathBuf::new(),
                recorder: "main.fls".into(),
            };
            EngineSession::start(Utf8Path::new("/"), command, SessionLimits::default()).unwrap()
        };
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..200 {
                        let session = start();
                        std::thread::yield_now();
                        assert!(session.runtime.path().join("socket").exists());
                    }
                });
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn only_runtimes_without_a_listener_are_removed() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = |name: &str| {
            let path = directory.path().join(format!("{RUNTIME_PREFIX}{name}"));
            fs::create_dir(&path).unwrap();
            path
        };
        let (abandoned, live, starting) = (runtime("a"), runtime("b"), runtime("c"));
        drop(Listener::bind(abandoned.join("socket")).unwrap());
        let _listener = Listener::bind(live.join("socket")).unwrap();
        remove_abandoned_runtimes(directory.path());
        assert!(!abandoned.exists());
        assert!(live.exists() && starting.exists());
    }
}
