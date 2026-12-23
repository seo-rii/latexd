//! Finds an engine for WebAssembly, compiles it, and creates its format.

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs, io,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Instant, SystemTime},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use wasmtime::{Config, InstancePre, Linker, Module};

use super::{
    Engine, STACK_BYTES,
    files::stamp,
    run_once,
    wasi::{self, Host},
};
use crate::{platform::to_guest, session::remove_least_recent};

/// Compiled engines and formats that are kept.
const CACHE_BYTES: u64 = 256 << 20;

/// How TeX Live builds the format of a program.
struct Recipe {
    program: &'static str,
    engine: &'static str,
    initial: &'static [&'static str],
}

const RECIPES: [Recipe; 2] = [
    Recipe {
        program: "pdflatex",
        engine: "pdftex",
        initial: &["-etex", "-translate-file=cp227.tcx", "*pdflatex.ini"],
    },
    Recipe {
        program: "latex",
        engine: "pdftex",
        initial: &["-etex", "-translate-file=cp227.tcx", "*latex.ini"],
    },
];

/// An engine that is prepared in the background. The native one runs until it is ready.
pub struct Preparation {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone)]
enum State {
    Preparing,
    Ready {
        engine: Arc<Engine>,
        /// What the format was made of.
        inputs: Arc<[(Utf8PathBuf, (u64, u64))]>,
    },
    Unusable,
}

impl Preparation {
    /// Starts to prepare the engine that does the same as `program`, if there is one. Sessions
    /// share it.
    pub fn of(program: &Utf8Path) -> Option<Arc<Self>> {
        static KNOWN: Mutex<BTreeMap<Utf8PathBuf, Arc<Preparation>>> = Mutex::new(BTreeMap::new());

        let name = program.file_stem()?.to_ascii_lowercase();
        let recipe = RECIPES.iter().find(|recipe| recipe.program == name)?;
        let source = find_engine(recipe.engine)?;
        let mut known = KNOWN.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(preparation) = known.get(program)
            && !preparation.is_outdated()
        {
            return Some(preparation.clone());
        }
        let preparation = Arc::new(Self {
            state: Mutex::new(State::Preparing),
            changed: Condvar::new(),
        });
        known.insert(program.to_owned(), preparation.clone());
        let (result, program) = (Finish(preparation.clone()), program.to_owned());
        let _ = std::thread::Builder::new()
            .name("latexd-prepare".into())
            // Creating a format runs the engine on this stack.
            .stack_size(STACK_BYTES + (8 << 20))
            .spawn(move || {
                let start = Instant::now();
                match prepare(recipe, &source, &program) {
                    Ok(state) => {
                        tracing::info!(
                            "checkpoints for {} are ready after {} ms",
                            recipe.program,
                            start.elapsed().as_millis()
                        );
                        result.0.set(state);
                    }
                    Err(error) => {
                        tracing::warn!("{} runs without checkpoints: {error:#}", recipe.program)
                    }
                }
            });
        Some(preparation)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn set(&self, state: State) {
        *self.lock() = state;
        self.changed.notify_all();
    }

    pub fn engine(&self) -> Option<Arc<Engine>> {
        match &*self.lock() {
            State::Ready { engine, .. } => Some(engine.clone()),
            _ => None,
        }
    }

    /// Waits until it is known whether the engine can be used.
    pub fn wait(&self) -> bool {
        let state = self
            .changed
            .wait_while(self.lock(), |state| matches!(state, State::Preparing))
            .unwrap_or_else(|error| error.into_inner());
        matches!(*state, State::Ready { .. })
    }

    /// Whether the packages that its format contains have changed.
    pub fn is_outdated(&self) -> bool {
        let State::Ready { inputs, .. } = self.lock().clone() else {
            return false;
        };
        !hold(&inputs)
    }
}

/// Marks an engine as unusable if its thread ends early.
struct Finish(Arc<Preparation>);

impl Drop for Finish {
    fn drop(&mut self) {
        if matches!(*self.0.lock(), State::Preparing) {
            self.0.set(State::Unusable);
        }
    }
}

fn hold(inputs: &[(Utf8PathBuf, (u64, u64))]) -> bool {
    inputs
        .iter()
        .all(|(path, known)| fs::metadata(path).ok().as_ref().and_then(stamp) == Some(*known))
}

/// `LATEXD_ENGINES` names a directory with engines. Otherwise they are next to the daemon or where
/// the user's other data is.
fn find_engine(name: &str) -> Option<PathBuf> {
    let directories = match env::var_os("LATEXD_ENGINES") {
        Some(given) => vec![Some(PathBuf::from(given))],
        None => vec![
            env::current_exe()
                .ok()
                .and_then(|program| Some(program.parent()?.join("engines"))),
            user_directory(UserDirectory::Data).map(|directory| directory.join("engines")),
        ],
    };
    directories
        .into_iter()
        .flatten()
        .map(|directory| directory.join(format!("{name}.wasm")))
        .find(|path| path.is_file())
}

#[derive(Clone, Copy)]
enum UserDirectory {
    Data,
    Cache,
}

fn user_directory(kind: UserDirectory) -> Option<PathBuf> {
    let variable = |name: &str| {
        let value = PathBuf::from(env::var_os(name)?);
        value.is_absolute().then_some(value)
    };
    let base = if cfg!(windows) {
        variable("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        variable("HOME")?.join(match kind {
            UserDirectory::Data => "Library/Application Support",
            UserDirectory::Cache => "Library/Caches",
        })
    } else {
        let (name, default) = match kind {
            UserDirectory::Data => ("XDG_DATA_HOME", ".local/share"),
            UserDirectory::Cache => ("XDG_CACHE_HOME", ".cache"),
        };
        variable(name).or_else(|| Some(variable("HOME")?.join(default)))?
    };
    Some(base.join("latexd"))
}

fn runtime() -> Result<&'static wasmtime::Engine> {
    static RUNTIME: OnceLock<Option<wasmtime::Engine>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let mut config = Config::new();
            config.epoch_interruption(true);
            config.max_wasm_stack(STACK_BYTES);
            wasmtime::Engine::new(&config)
                .inspect_err(|error| tracing::warn!("WebAssembly is not available: {error:?}"))
                .ok()
        })
        .as_ref()
        .context("this system cannot run WebAssembly")
}

fn prepare(recipe: &'static Recipe, source: &PathBuf, program: &Utf8Path) -> Result<State> {
    let runtime = runtime()?;
    let bytes = fs::read(source).with_context(|| format!("failed to read {}", source.display()))?;
    let cache = env::var_os("LATEXD_CACHE")
        .map(PathBuf::from)
        .or_else(|| user_directory(UserDirectory::Cache))
        .and_then(|directory| Utf8PathBuf::from_path_buf(directory).ok())
        .context("the user has no directory for caches")?;
    fs::create_dir_all(&cache).with_context(|| format!("failed to create {cache}"))?;
    let digest = blake3::hash(&bytes).to_hex();
    let module = compile(runtime, &bytes, &cache.join(format!("{digest:.32}.engine")))?;
    let mut linker = Linker::new(runtime);
    let linked = wasi::define(&mut linker)
        .and_then(|()| linker.instantiate_pre(&module))
        .map_err(anyhow::Error::from)
        .with_context(|| format!("{} does not fit", source.display()))?;

    // TeX Live finds its files from the directory of the program.
    let resolved = Utf8PathBuf::from_path_buf(fs::canonicalize(program)?)
        .map_err(|_| anyhow::anyhow!("the path of {program} is not UTF-8"))?;
    let directory = crate::platform::plain(resolved)
        .parent()
        .map(Utf8Path::to_owned)
        .context("the engine has no directory")?;
    let configuration = configuration_path(recipe, &directory)?;
    let environment = environment(env::vars_os(), &configuration);
    let arguments = |rest: &[String]| {
        let mut arguments = vec![
            format!("{}/{}", to_guest(&directory), recipe.engine),
            format!("-progname={}", recipe.program),
        ];
        arguments.extend_from_slice(rest);
        arguments
    };

    let key = blake3::hash(format!("{digest}\0{directory}\0{configuration}").as_bytes()).to_hex();
    let format = cache.join(format!("{}-{key:.32}.fmt", recipe.program));
    let record = format.with_extension("inputs");
    let inputs = match read_record(&record) {
        Some(inputs) if format.is_file() && hold(&inputs) => {
            for file in [&format, &record] {
                touch(file);
            }
            inputs
        }
        _ => {
            let mut initial = vec!["-ini".to_owned(), format!("-jobname={}", recipe.program)];
            initial.push("-interaction=nonstopmode".to_owned());
            initial.extend(recipe.initial.iter().map(|&text| text.to_owned()));
            let inputs = create_format(
                recipe,
                (runtime, &linked),
                arguments(&initial),
                &environment,
                &format,
            )?;
            write_record(&record, &inputs)?;
            inputs
        }
    };
    remove_least_recent(cache.as_std_path(), CACHE_BYTES, fs::Metadata::accessed);
    Ok(State::Ready {
        engine: Arc::new(Engine {
            engine: runtime.clone(),
            linked,
            arguments: arguments(&[format!("-fmt={}", to_guest(&format))]),
            environment,
            installed: Arc::default(),
        }),
        inputs: inputs.into(),
    })
}

/// Compiling takes a few seconds, so the result is kept.
fn compile(runtime: &wasmtime::Engine, bytes: &[u8], cached: &Utf8Path) -> Result<Module> {
    if cached.is_file() {
        // SAFETY: the file was made by `Module::serialize` below. It is in the user's own directory,
        // like the program that runs here. The runtime checks that its own version has written it.
        match unsafe { Module::deserialize_file(runtime, cached) } {
            Ok(module) => {
                touch(cached);
                return Ok(module);
            }
            Err(error) => tracing::debug!("compiling the engine again: {error:?}"),
        }
    }
    let module = Module::new(runtime, bytes)
        .map_err(anyhow::Error::from)
        .context("the engine cannot be compiled")?;
    if let Ok(compiled) = module.serialize() {
        replace(cached, &compiled)?;
    }
    Ok(module)
}

/// The time of the last change stays, because others compare it with that of a format they use.
fn touch(path: &Utf8Path) {
    if let Ok(file) = fs::OpenOptions::new().append(true).open(path) {
        let _ = file.set_times(fs::FileTimes::new().set_accessed(SystemTime::now()));
    }
}

fn replace(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    let directory = path.parent().context("the cache has no directory")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    io::Write::write_all(&mut file, bytes)?;
    file.persist(path)
        .with_context(|| format!("failed to write {path}"))?;
    Ok(())
}

/// The directories of `texmf.cnf`, as the installed TeX Live finds them.
fn configuration_path(recipe: &Recipe, directory: &Utf8Path) -> Result<String> {
    let next_to = which::which_in("kpsewhich", Some(directory), directory);
    let kpsewhich = next_to
        .or_else(|_| which::which("kpsewhich"))
        .context("`kpsewhich` is not installed")?;
    let output = std::process::Command::new(kpsewhich)
        .args(["-all", "-progname", recipe.program, "texmf.cnf"])
        .output()?;
    let found = String::from_utf8(output.stdout).context("paths of TeX Live are not UTF-8")?;
    let directories = found
        .lines()
        .filter_map(|line| Utf8Path::new(line.trim()).parent())
        .map(to_guest)
        .collect::<Vec<_>>();
    if directories.is_empty() {
        bail!("only TeX Live is supported, and it has no `texmf.cnf`");
    }
    Ok(directories.join(":"))
}

/// The engine sees the user's variables, with paths in its own form.
fn environment(
    variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    configuration: &str,
) -> Vec<(String, String)> {
    let mut environment = variables
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| !name.is_empty() && !name.contains('=') && name != "TEXMFCNF")
        .map(|(name, value)| {
            let value = if cfg!(windows) && (value.contains(":\\") || value.contains(":/")) {
                let paths = value.split(';').map(|path| to_guest(Utf8Path::new(path)));
                paths.collect::<Vec<_>>().join(":")
            } else {
                value
            };
            (name, value)
        })
        .collect::<Vec<_>>();
    environment.push(("TEXMFCNF".into(), configuration.into()));
    if cfg!(windows) && !environment.iter().any(|(name, _)| name == "HOME") {
        let profile = environment.iter().find(|(name, _)| name == "USERPROFILE");
        if let Some((_, home)) = profile.cloned() {
            environment.push(("HOME".into(), home));
        }
    }
    environment
}

type Inputs = Vec<(Utf8PathBuf, (u64, u64))>;

fn create_format(
    recipe: &Recipe,
    (runtime, linked): (&wasmtime::Engine, &InstancePre<Host>),
    arguments: Vec<String>,
    environment: &[(String, String)],
    target: &Utf8Path,
) -> Result<Inputs> {
    let empty = tempfile::tempdir()?;
    let directory = Utf8Path::from_path(empty.path()).context("a temporary path is not UTF-8")?;
    let directory = Utf8PathBuf::from_path_buf(fs::canonicalize(directory)?)
        .map(crate::platform::plain)
        .map_err(|_| anyhow::anyhow!("a temporary path is not UTF-8"))?;
    let (status, files) = run_once(runtime, linked, &directory, arguments, environment.to_vec())?;
    let output = |name: &str| files.output(&format!("{}/{name}", to_guest(&directory)));
    let format = format!("{}.fmt", recipe.program);
    let Some(format) = output(&format).filter(|_| status == 0) else {
        let mut log = Vec::new();
        for part in output(&format!("{}.log", recipe.program))
            .into_iter()
            .flat_map(|log| log.parts())
        {
            log.extend_from_slice(part);
        }
        let log = String::from_utf8_lossy(&log);
        let error = log.lines().find(|line| line.starts_with('!'));
        bail!(
            "its format cannot be created (status {status}): {}",
            error.unwrap_or("there is no error message")
        );
    };
    format
        .store(target)
        .with_context(|| format!("failed to write {target}"))?;
    let mut inputs = files
        .installed_files()
        // They only tell which files exist, and change with every package that is installed.
        .filter(|(path, _)| path.file_name() != Some("ls-R"))
        .map(|(path, stamp)| (path.to_owned(), stamp))
        .collect::<Vec<_>>();
    inputs.sort();
    Ok(inputs)
}

fn write_record(path: &Utf8Path, inputs: &Inputs) -> Result<()> {
    let mut text = String::new();
    for (path, (size, modified)) in inputs {
        let _ = writeln!(text, "{size}:{modified}:{path}");
    }
    replace(path, text.as_bytes())
}

fn read_record(path: &Utf8Path) -> Option<Inputs> {
    fs::read_to_string(path)
        .ok()?
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, ':');
            let numbers = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            Some((parts.next()?.into(), numbers))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_use_of_a_format_does_not_look_like_a_change() {
        let directory = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(directory.path().join("latex.fmt")).unwrap();
        fs::write(&path, "format").unwrap();
        let before = fs::metadata(&path).unwrap();
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let file = fs::File::options().append(true).open(&path).unwrap();
        file.set_times(fs::FileTimes::new().set_accessed(before.accessed().unwrap() - day))
            .unwrap();
        touch(&path);
        let after = fs::metadata(&path).unwrap();
        assert_eq!(stamp(&after), stamp(&before));
        assert!(after.accessed().unwrap() >= before.accessed().unwrap());
    }
}
