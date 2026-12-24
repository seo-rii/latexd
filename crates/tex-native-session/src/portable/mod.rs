//! Runs TeX engines that are compiled for WebAssembly, on systems where a native engine cannot be
//! copied while it runs.
//!
//! The engine is the program of TeX Live, and it uses the packages and fonts that are installed.
//! This module is the operating system that it sees. Before the main loop of TeX reads the next
//! line of a file, the engine tells so. It then keeps everything in its memory, and nothing on the
//! stack that it needs again, so copies of the memory and of the open files are a checkpoint.

mod convert;
mod files;
mod fonts;
mod prepare;
mod programs;
mod wasi;

use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};

use camino::Utf8PathBuf;
use wasmtime::{Caller, Global, InstancePre, Memory, Store, UpdateDeadline};

pub use self::{
    convert::{Conversion, Converter},
    prepare::Preparation,
};
use self::{
    files::{CHUNK, Files, InstalledFiles, share_of},
    programs::{Allowed, Programs},
    wasi::{Exit, Host},
};
use crate::{
    handles::{Draft, DraftText, Frozen},
    platform::to_guest,
    session::{Event, Mark},
};

/// How deep TeX may nest its functions, for example for boxes in boxes.
const STACK_BYTES: usize = 32 << 20;
/// The engine cannot use what it remembers of an image.
const EXIT_IMAGE_CHANGED: i32 = 97;
/// The engine needs another program, which it cannot start.
const EXIT_PROGRAM_NEEDED: i32 = 96;
/// Checkpoints are closer together this far before an edit.
const NEAR_BYTES: usize = 4096;
/// A checkpoint may take this part of the time between two of them.
const CHECKPOINT_SHARE: u32 = 6;

/// An engine that is ready to run.
pub struct Engine {
    engine: wasmtime::Engine,
    linked: InstancePre<Host>,
    /// What the engine is called with before the arguments of the document.
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
    /// Directory of the other programs of its TeX Live.
    programs: Utf8PathBuf,
    installed: Arc<InstalledFiles>,
    /// For XeTeX.
    pub converter: Option<Arc<Converter>>,
}

/// What stays the same in all runs of a session.
#[derive(Debug, Clone)]
pub struct Session {
    pub root: Utf8PathBuf,
    /// Working directory relative to the root.
    pub directory: Utf8PathBuf,
    pub arguments: Vec<String>,
    pub epoch: u64,
    /// Directory of compressed images.
    pub images: Utf8PathBuf,
    /// Minimum time between checkpoints.
    pub interval: Duration,
    /// Whether the document may run any command.
    pub unrestricted: bool,
}

/// A run before it reads an input line.
pub struct Checkpoint {
    engine: Arc<Engine>,
    session: Arc<Session>,
    memory: Vec<Arc<[u8]>>,
    /// The top of the stack for whoever continues.
    stack: i32,
    files: Files,
    cost: Duration,
    /// Nothing is left of the last line, so other text can follow.
    pub finished: bool,
}

impl Checkpoint {
    /// Continues from here, which can be repeated any number of times.
    pub fn resume(
        self: &Arc<Self>,
        run: u64,
        mark: Option<Mark>,
        draft: Option<Draft>,
        events: &Sender<Event>,
    ) -> io::Result<Running> {
        start(Run {
            id: run,
            engine: self.engine.clone(),
            session: self.session.clone(),
            from: Some(self.clone()),
            mark,
            draft,
            events: events.clone(),
        })
    }

    /// Bytes that it takes: all of them with shared ones split between their users, and those that
    /// nobody shares.
    pub fn memory(&self) -> (u64, u64) {
        let (memory, files) = (share_of(self.memory.iter()), self.files.memory());
        (memory.0 + files.0, memory.1 + files.1)
    }
}

impl Stop {
    /// Ends the program in `store` when this run is stopped, and not when others are.
    fn watch(self: &Arc<Self>, store: &mut Store<Host>) -> anyhow::Result<()> {
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback({
            let stop = self.clone();
            move |_| {
                stop.check().map_err(wasmtime::Error::msg)?;
                Ok(UpdateDeadline::Continue(1))
            }
        });
        // It may have been stopped before the deadline was set.
        self.check().map_err(anyhow::Error::msg)
    }

    fn check(&self) -> Result<(), &'static str> {
        if self.asked.load(Ordering::SeqCst) {
            return Err("the run was abandoned");
        }
        Ok(())
    }
}

/// Stops a run from outside.
#[derive(Clone)]
pub struct Running {
    engine: wasmtime::Engine,
    stop: Arc<Stop>,
}

#[derive(Default)]
struct Stop {
    asked: AtomicBool,
    /// Held while the outputs are written.
    storing: Mutex<()>,
}

impl Running {
    /// When this returns, the run does not write any files.
    pub fn stop(&self) {
        self.stop.asked.store(true, Ordering::SeqCst);
        self.engine.increment_epoch();
        drop(self.stop.storing.lock());
    }
}

struct Run {
    id: u64,
    engine: Arc<Engine>,
    session: Arc<Session>,
    from: Option<Arc<Checkpoint>>,
    mark: Option<Mark>,
    draft: Option<Draft>,
    events: Sender<Event>,
}

/// Starts a run at the beginning of the document.
pub fn start_cold(
    engine: &Arc<Engine>,
    session: Session,
    run: u64,
    events: &Sender<Event>,
) -> io::Result<Running> {
    start(Run {
        id: run,
        engine: engine.clone(),
        session: Arc::new(session),
        from: None,
        mark: None,
        draft: None,
        events: events.clone(),
    })
}

fn start(run: Run) -> io::Result<Running> {
    let running = Running {
        engine: run.engine.engine.clone(),
        stop: Arc::default(),
    };
    let (id, events, stop) = (run.id, run.events.clone(), running.stop.clone());
    std::thread::Builder::new()
        .name("latexd-engine".into())
        // Rust code runs on the same stack.
        .stack_size(STACK_BYTES + (8 << 20))
        .spawn(move || {
            let event = execute(run, &stop).unwrap_or_else(|error| {
                if !stop.asked.load(Ordering::SeqCst) {
                    tracing::warn!("the engine for WebAssembly stopped: {error:#}");
                }
                Event::Closed { run: id }
            });
            let _ = events.send(event);
        })?;
    Ok(running)
}

fn execute(run: Run, stop: &Arc<Stop>) -> anyhow::Result<Event> {
    let (engine, session) = (&run.engine, &run.session);
    let files = match &run.from {
        None => Files::new(&session.root, &session.images, engine.installed.clone()),
        Some(from) => {
            let mut files = from.files.clone();
            match run.draft.as_ref().map(|draft| &draft.text) {
                Some(DraftText::Ending(text)) => files.replace_rest(text),
                Some(DraftText::Line { text, places }) => {
                    files.reload()?;
                    files.add_line(text, places);
                }
                None => files.reload()?,
            }
            files
        }
    };
    let mut arguments = engine.arguments.clone();
    arguments.extend(session.arguments.iter().cloned());
    let mut environment = engine.environment.clone();
    let working_directory = to_guest(&session.root.join(&session.directory));
    for (name, value) in [
        ("LATEXD_DIRECTORY", working_directory.trim_end_matches('/')),
        ("LATEXD_PROGRAMS", "stop"),
        ("LATEXD_SESSION_PACKED", &to_guest(&session.images)),
        ("SOURCE_DATE_EPOCH", &session.epoch.to_string()),
        ("FORCE_SOURCE_DATE", "1"),
        ("max_print_line", "10000"),
        ("error_line", "254"),
        ("half_error_line", "238"),
    ] {
        environment.retain(|(known, _)| known != name);
        environment.push((name.to_owned(), value.to_owned()));
    }
    let resumed_at = run.from.as_ref().map_or(Duration::ZERO, |from| from.cost);
    let pacing = Pacing {
        started: Instant::now(),
        resumed_at,
        paused: Duration::ZERO,
        last: resumed_at,
        interval: session.interval,
        mark: run.mark.clone(),
    };
    let recorder = run.draft.is_none().then(|| Recorder {
        run: run.id,
        engine: engine.clone(),
        session: session.clone(),
        events: run.events.clone(),
        stop: stop.clone(),
        last: run
            .from
            .as_ref()
            .map(|from| (from.stack, from.memory.clone())),
    });
    let mut host = Host::new(
        files,
        arguments,
        environment,
        session.epoch,
        pacing,
        recorder,
    );
    if run.draft.is_none() {
        let directory = session.root.join(&session.directory);
        let allowed = if session.unrestricted {
            Allowed::Everything
        } else {
            Allowed::Harmless
        };
        let mut programs = Programs::new(allowed, &directory, session.epoch, stop);
        programs.installation = Some(engine.programs.clone());
        host.programs = Some(programs);
    }
    let mut store = Store::new(&engine.engine, host);
    stop.watch(&mut store)?;
    let machine = Machine::new(&engine.linked, &mut store)?;
    let result = match &run.from {
        None => machine.start.call(&mut store, ()),
        Some(from) => {
            machine.restore(&mut store, from)?;
            let missing = || anyhow::anyhow!("the engine cannot continue");
            machine.resume.ok_or_else(missing)?.call(&mut store, ())
        }
    };
    let status = exit_status(result)?;
    let total = store.data().pacing.now();
    let files = &store.data().files;
    if status == EXIT_PROGRAM_NEEDED {
        return Ok(Event::ProgramNeeded { run: run.id });
    }
    if status == EXIT_IMAGE_CHANGED {
        anyhow::bail!("an image differs from what the engine remembers");
    }
    let storing = stop.storing.lock();
    stop.check().map_err(anyhow::Error::msg)?;
    let stored = match &run.draft {
        Some(draft) => {
            if let Some((output, target)) = &draft.transcript {
                let _ = files.store_one(output, target);
            }
            files.store_one(&draft.output, &draft.target)
        }
        None => files.store(),
    };
    drop(storing);
    let status = if stored.is_ok() { status & 0xff } else { 96 };
    let programs = store.data().programs.as_ref();
    let programs = programs.map_or(0, |programs| programs.count);
    // Those before the checkpoint count too.
    let programs = programs.max(files.ran_program.into());
    let mut fields = format!("F\0{status}\0{}\0{programs}\0", total.as_micros());
    files.report_slow_lines(&mut fields);
    files.report_outputs(&mut fields);
    files.report_log(&mut fields);
    Ok(Event::Finished {
        run: run.id,
        fields: fields.into_bytes(),
    })
}

fn exit_status(result: wasmtime::Result<()>) -> anyhow::Result<i32> {
    match result {
        Ok(()) => Ok(0),
        Err(error) => match error.downcast_ref::<Exit>() {
            Some(Exit(status)) => Ok(*status),
            None => Err(error.into()),
        },
    }
}

/// Makes the checkpoints of a run.
pub struct Recorder {
    run: u64,
    engine: Arc<Engine>,
    session: Arc<Session>,
    events: Sender<Event>,
    stop: Arc<Stop>,
    /// The top of the stack in the main loop, and the memory of the last checkpoint.
    last: Option<(i32, Vec<Arc<[u8]>>)>,
}

/// The engine is about to read the next line of this file.
fn before_line(
    mut caller: Caller<'_, Host>,
    descriptor: i32,
    finished: i32,
) -> wasmtime::Result<()> {
    let host = caller.data_mut();
    let Some(line) = host.files.next_line(descriptor) else {
        return Ok(());
    };
    let (finished, begun) = (finished != 0, host.files.has_auxiliary_file());
    if host.recorder.is_none() || !host.pacing.wants(&line, finished, begun) {
        return Ok(());
    }
    let start = Instant::now();
    let Some(Parts {
        memory,
        stack,
        pages,
    }) = host.parts
    else {
        return Ok(());
    };
    let stack = stack.get(&mut caller).i32().unwrap_or_default();
    let (bytes, host) = memory.data_and_store_mut(&mut caller);
    let Some(recorder) = &mut host.recorder else {
        return Ok(());
    };
    let (stack, before) = recorder.last.take().unwrap_or((stack, Vec::new()));
    let memory = copy(bytes, &before);
    recorder.last = Some((stack, memory.clone()));
    let pages = pages
        .and_then(|address| bytes.get(address..address + 4)?.try_into().ok())
        .map_or(0, |bytes| i32::from_le_bytes(bytes).max(0) as u64);
    let cost = host.pacing.now();
    let mut fields = format!(
        "C\0{}\0{}\0{}\0{}\0{pages}\0",
        recorder.run,
        0,
        cost.as_micros(),
        0,
    );
    host.files.report_log(&mut fields);
    let checkpoint = Checkpoint {
        engine: recorder.engine.clone(),
        session: recorder.session.clone(),
        memory,
        stack,
        files: host.files.clone(),
        cost,
        finished,
    };
    // What it has read may already belong to a later revision.
    recorder.stop.check().map_err(wasmtime::Error::msg)?;
    let event = Event::Checkpoint {
        run: recorder.run,
        cost,
        pages,
        engine: Frozen::Memory(Arc::new(checkpoint)),
        fields: fields.into_bytes(),
    };
    if recorder.events.send(event).is_err() {
        return Err(wasmtime::Error::msg("nobody waits for the engine"));
    }
    host.pacing.resume(start.elapsed());
    Ok(())
}

/// An engine has about a hundred megabytes, and copying them takes longer than small edits do.
const COPIERS: usize = 4;

/// Most of the memory is the same as before, so checkpoints share it.
fn copy(memory: &[u8], before: &[Arc<[u8]>]) -> Vec<Arc<[u8]>> {
    let part = memory.len().div_ceil(CHUNK * COPIERS).max(1);
    std::thread::scope(|scope| {
        let copiers = memory
            .chunks(part * CHUNK)
            .enumerate()
            .map(|(index, memory)| {
                scope.spawn(move || {
                    let before = before.get(index * part..).unwrap_or_default();
                    memory
                        .chunks_exact(CHUNK)
                        .enumerate()
                        .map(|(index, chunk)| match before.get(index) {
                            Some(known) if chunk == &**known => known.clone(),
                            _ => chunk.into(),
                        })
                        .collect::<Vec<Arc<[u8]>>>()
                })
            })
            .collect::<Vec<_>>();
        copiers
            .into_iter()
            .flat_map(|copier| copier.join().expect("copying does not fail"))
            .collect()
    })
}

fn restore(memory: &mut [u8], saved: &[Arc<[u8]>]) {
    let part = saved.len().div_ceil(COPIERS).max(1);
    std::thread::scope(|scope| {
        for (memory, saved) in memory.chunks_mut(part * CHUNK).zip(saved.chunks(part)) {
            scope.spawn(move || {
                for (chunk, saved) in memory.chunks_exact_mut(CHUNK).zip(saved) {
                    // A new engine already has much of it, and zeros elsewhere.
                    if chunk != &**saved {
                        chunk.copy_from_slice(saved);
                    }
                }
            });
        }
    });
}

/// Decides when a run makes a checkpoint.
pub struct Pacing {
    started: Instant,
    resumed_at: Duration,
    /// Time that was spent on checkpoints.
    paused: Duration,
    last: Duration,
    interval: Duration,
    mark: Option<Mark>,
}

impl Pacing {
    /// Time that a run from the beginning needs to come here.
    fn now(&self) -> Duration {
        self.resumed_at + self.started.elapsed().saturating_sub(self.paused)
    }

    /// `finished` tells that nothing is left of the line before, and `begun` that the document
    /// has begun.
    fn wants(&mut self, line: &files::Line<'_>, finished: bool, begun: bool) -> bool {
        let now = self.now();
        let since = now.saturating_sub(self.last);
        self.mark
            .take_if(|mark| mark.path == line.path && mark.offset < line.start);
        let before = self.mark.as_ref().and_then(|mark| {
            (mark.path == line.path)
                .then(|| (mark.offset + 1).saturating_sub(line.start + line.bytes.len()))
        });
        // The auxiliary files are read when the document begins, and they change between runs. TeX
        // looks for an argument behind the last package, so it may have read the line already.
        const BEGIN: &[u8] = b"\\begin{document}";
        let begins =
            line.bytes.starts_with(BEGIN) || (!begun && line.previous().starts_with(BEGIN));
        if before == Some(0) || begins {
            return since > Duration::from_millis(5);
        }
        // The marked line may be inside of a macro, where no checkpoint can be made. The end of a
        // line is a better place than its beginning, because less has to be done again.
        let near = before.is_some_and(|before| before < NEAR_BYTES);
        let (part, times) = match (near || !begun, finished) {
            (true, _) => (3, 1),
            (false, true) => (1, 1),
            (false, false) => (1, 2),
        };
        since >= self.interval * times / part && since >= now * times / 25 / part
    }

    fn resume(&mut self, pause: Duration) {
        self.paused += pause;
        self.last = self.now();
        self.interval = self.interval.max(pause * CHECKPOINT_SHARE);
    }
}

/// The parts of an engine that a checkpoint consists of.
#[derive(Clone, Copy)]
pub struct Parts {
    memory: Memory,
    stack: Global,
    /// Address of the number of finished pages.
    pages: Option<usize>,
}

/// An engine that is loaded.
struct Machine {
    parts: Parts,
    start: wasmtime::TypedFunc<(), ()>,
    /// The program that makes PDF has none.
    resume: Option<wasmtime::TypedFunc<(), ()>>,
}

impl Machine {
    fn new(linked: &InstancePre<Host>, store: &mut Store<Host>) -> anyhow::Result<Self> {
        let instance = linked.instantiate(&mut *store)?;
        let missing = |name: &str| anyhow::anyhow!("the engine does not have `{name}`");
        let memory = instance
            .get_memory(&mut *store, "memory")
            .ok_or_else(|| missing("memory"))?;
        let stack = instance
            .get_global(&mut *store, "__stack_pointer")
            .ok_or_else(|| missing("__stack_pointer"))?;
        let pages = ["totalpages", "total_pages"]
            .into_iter()
            .find_map(|name| instance.get_global(&mut *store, name))
            .and_then(|address| address.get(&mut *store).i32())
            .map(|address| address as u32 as usize);
        let mut function = |name: &str| instance.get_typed_func(&mut *store, name).ok();
        let start = function("_start").ok_or_else(|| missing("_start"))?;
        let resume = function("latexd_continue");
        let parts = Parts {
            memory,
            stack,
            pages,
        };
        store.data_mut().parts = Some(parts);
        Ok(Self {
            parts,
            start,
            resume,
        })
    }

    fn restore(&self, store: &mut Store<Host>, from: &Checkpoint) -> anyhow::Result<()> {
        const WASM_PAGE: usize = 65_536;
        let memory = self.parts.memory;
        let have = memory.data_size(&*store);
        let missing = (from.memory.len() * CHUNK).saturating_sub(have) / WASM_PAGE;
        if missing > 0 {
            memory.grow(&mut *store, missing as u64)?;
        }
        restore(memory.data_mut(&mut *store), &from.memory);
        Ok(self.parts.stack.set(store, from.stack.into())?)
    }
}

/// Runs a program without checkpoints, for example to create a format, and returns its files.
#[allow(clippy::too_many_arguments)]
fn run_once(
    engine: &wasmtime::Engine,
    linked: &InstancePre<Host>,
    files: Files,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
    epoch: u64,
    programs: Option<Programs>,
    stop: &Arc<Stop>,
) -> anyhow::Result<(i32, Host)> {
    let pacing = Pacing {
        started: Instant::now(),
        resumed_at: Duration::ZERO,
        paused: Duration::ZERO,
        last: Duration::ZERO,
        interval: Duration::ZERO,
        mark: None,
    };
    let mut host = Host::new(files, arguments, environment, epoch, pacing, None);
    host.said = Some(Vec::new());
    host.programs = programs;
    let mut store = Store::new(engine, host);
    stop.watch(&mut store)?;
    let machine = Machine::new(linked, &mut store)?;
    let status = exit_status(machine.start.call(&mut store, ()))?;
    Ok((status, store.into_data()))
}
