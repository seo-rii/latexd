//! Finds an engine for WebAssembly, compiles it, and creates its format.

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Instant, SystemTime},
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use wasmtime::{Config, InstancePre, Linker, Module};

use super::{
    Converter, Engine, STACK_BYTES,
    files::{Files, stamp},
    fonts, run_once,
    wasi::{self, Host},
};
use crate::{
    platform::to_guest,
    session::{is_font_cache, remove_least_recent},
};

/// Compiled engines and formats that are kept.
const CACHE_BYTES: u64 = 256 << 20;
/// How much of the last words of an engine an error quotes.
const ERROR_BYTES: usize = 2048;

/// How TeX Live builds the format of a program.
struct Recipe {
    program: &'static str,
    engine: &'static str,
    initial: &'static [&'static str],
}

const RECIPES: [Recipe; 4] = [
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
    Recipe {
        program: "xelatex",
        engine: "xetex",
        initial: &["-etex", "xelatex.ini"],
    },
    Recipe {
        program: "lualatex",
        engine: "luahbtex",
        initial: &["lualatex.ini"],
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
            // C code jumps out of functions with them.
            config.wasm_exceptions(true);
            wasmtime::Engine::new(&config)
                .inspect_err(|error| tracing::warn!("WebAssembly is not available: {error:?}"))
                .ok()
        })
        .as_ref()
        .context("this system cannot run WebAssembly")
}

fn prepare(recipe: &'static Recipe, source: &Path, program: &Utf8Path) -> Result<State> {
    let cache = env::var_os("LATEXD_CACHE")
        .map(PathBuf::from)
        .or_else(|| user_directory(UserDirectory::Cache))
        .and_then(|directory| Utf8PathBuf::from_path_buf(directory).ok())
        .context("the user has no directory for caches")?;
    fs::create_dir_all(&cache).with_context(|| format!("failed to create {cache}"))?;
    let _alone = alone(&cache.join(format!("{}.lock", recipe.engine)));
    let (runtime, linked, digest) = load(source, &cache)?;

    // TeX Live finds its files from the directory of the program. It ends when there is no such
    // file, and on Windows its name has an extension.
    let resolved = Utf8PathBuf::from_path_buf(fs::canonicalize(program)?)
        .map(crate::platform::plain)
        .map_err(|_| anyhow::anyhow!("the path of {program} is not UTF-8"))?;
    let directory = resolved
        .parent()
        .map(Utf8Path::to_owned)
        .context("the engine has no directory")?;
    let installation = Installation::of(recipe, directory)?;
    let configuration = installation.configuration_path()?;
    let mut environment = environment(env::vars_os(), &configuration);
    // What the engine needs in addition, and the files that this depends on.
    let (variables, needed) = match recipe.engine {
        "xetex" => prepare_xetex(source, &installation, &cache)?,
        "luahbtex" => prepare_luatex(&installation, &cache)?,
        _ => Default::default(),
    };
    for (name, value) in variables {
        environment.retain(|(known, _)| known != name);
        environment.push((name.to_owned(), value));
    }
    let arguments = |rest: &[String]| {
        let mut arguments = vec![to_guest(&resolved), format!("-progname={}", recipe.program)];
        arguments.extend_from_slice(rest);
        arguments
    };

    let directory = &installation.programs;
    let key = blake3::hash(format!("{digest}\0{directory}\0{configuration}").as_bytes()).to_hex();
    let format = cache.join(format!("{}-{key:.32}.fmt", recipe.program));
    let record = format.with_extension("inputs");
    let mut inputs = match read_record(&record) {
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
                (&runtime, &linked),
                arguments(&initial),
                &environment,
                &format,
            )?;
            write_record(&record, &inputs)?;
            inputs
        }
    };
    inputs.extend(needed);
    let converter = match recipe.engine {
        "xetex" => {
            Converter::find(source, &cache, directory, &environment).unwrap_or_else(|error| {
                tracing::warn!("the installed `xdvipdfmx` has to compress images again: {error:#}");
                None
            })
        }
        _ => None,
    };
    remove_least_recent(cache.as_std_path(), CACHE_BYTES, fs::Metadata::accessed);
    Ok(State::Ready {
        engine: Arc::new(Engine {
            engine: runtime,
            linked,
            arguments: {
                let mut rest = vec![format!("-fmt={}", to_guest(&format))];
                if recipe.engine == "luahbtex" {
                    // It has none, but would load the files for them if any command may run.
                    rest.push("--nosocket".to_owned());
                }
                arguments(&rest)
            },
            environment,
            programs: installation.programs.clone(),
            installed: Arc::default(),
            converter: converter.map(Arc::new),
        }),
        inputs: inputs.into(),
    })
}

/// One process at a time makes what is missing, and the others find it. This ends with the file.
fn alone(path: &Utf8Path) -> Option<fs::File> {
    let mut options = fs::OpenOptions::new();
    // Windows does not lock a file that is only open for appending.
    options.create(true).write(true).truncate(false);
    let file = options.open(path).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// Reads a program and makes it ready to run. The last part of the result identifies it.
pub fn load(
    source: &Path,
    cache: &Utf8Path,
) -> Result<(wasmtime::Engine, InstancePre<Host>, String)> {
    let runtime = runtime()?;
    let bytes = fs::read(source).with_context(|| format!("failed to read {}", source.display()))?;
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let module = compile(runtime, &bytes, &cache.join(format!("{digest:.32}.engine")))?;
    let mut linker = Linker::new(runtime);
    let linked = wasi::define(&mut linker)
        .and_then(|()| linker.instantiate_pre(&module))
        .map_err(anyhow::Error::from)
        .with_context(|| format!("{} does not fit", source.display()))?;
    Ok((runtime.clone(), linked, digest))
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
    if let Ok(compiled) = module.serialize()
        && let Err(error) = replace(cached, &compiled)
    {
        // Windows does not replace the file of an engine that another process runs.
        tracing::debug!("the compiled engine is not kept: {error:#}");
    }
    Ok(module)
}

/// The time of the last change stays, because others compare it with that of a format they use.
fn touch(path: &Utf8Path) {
    if let Ok(file) = fs::OpenOptions::new().append(true).open(path) {
        let _ = file.set_times(fs::FileTimes::new().set_accessed(SystemTime::now()));
    }
}

/// A file that is right already keeps its time, because checkpoints end when a file that they have
/// read is newer.
pub fn replace(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|known| known == bytes) {
        return Ok(());
    }
    let directory = path.parent().context("the cache has no directory")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    io::Write::write_all(&mut file, bytes)?;
    file.persist(path)
        .with_context(|| format!("failed to write {path}"))?;
    Ok(())
}

/// Variables for an engine, and files that they depend on.
type Needs = (Vec<(&'static str, String)>, Inputs);

/// XeTeX needs data of ICU, which are next to the engine, and the fonts that it can find by name.
fn prepare_xetex(source: &Path, installation: &Installation, cache: &Utf8Path) -> Result<Needs> {
    let directory = source
        .parent()
        .and_then(Utf8Path::from_path)
        .context("the path of the engine is not UTF-8")?;
    let is_data = |name: &str| name.starts_with("icudt") && name.ends_with(".dat");
    if !directory
        .read_dir_utf8()?
        .flatten()
        .any(|entry| is_data(entry.file_name()))
    {
        bail!("there is no `icudt*.dat` in {directory}");
    }
    let trees = ["TEXMFDIST", "TEXMFLOCAL"]
        .iter()
        .filter_map(|name| installation.variable(name).ok())
        .map(Utf8PathBuf::from)
        .collect::<Vec<_>>();
    let list = cache.join("fonts.txt");
    let inputs = fonts::list(&list, &trees)?;
    let mut variables = vec![
        ("ICU_DATA", to_guest(directory)),
        ("LATEXD_FONTS", to_guest(&list)),
    ];
    if cfg!(target_os = "macos") {
        variables.push(("LATEXD_CORE_TEXT", "1".into()));
    }
    Ok((variables, inputs))
}

/// The index that luaotfload makes of all fonts.
const FONT_INDEX: &str = "luatex-cache/generic/names/luaotfload-names.lua.gz";

/// LuaTeX remembers what it has learned about fonts. Its compiled form differs from that of the
/// installed program, so there is another place for it, with a copy of the installed one's index.
fn prepare_luatex(installation: &Installation, cache: &Utf8Path) -> Result<Needs> {
    let own = cache.join("luatex");
    let installed = installation.variable("TEXMFCACHE")?;
    let separator = if cfg!(windows) { ';' } else { ':' };
    let caches = installed
        .split(separator)
        .filter(|path| !path.is_empty())
        .map(Utf8PathBuf::from)
        .collect::<Vec<_>>();
    let find = || {
        caches
            .iter()
            .filter_map(|cache| {
                let index = cache.join(FONT_INDEX);
                let known = fs::metadata(&index).ok().as_ref().and_then(stamp)?;
                Some((index, known))
            })
            .max_by_key(|(_, (_, modified))| *modified)
    };
    let index = match find() {
        Some(index) => index,
        None => {
            // The first document with this engine would make it, too.
            let made = std::process::Command::new(installation.find("luaotfload-tool")?)
                .arg("--update")
                .output()?;
            find().with_context(|| {
                let said = String::from_utf8_lossy(&made.stderr).trim().to_owned();
                format!("luaotfload has no index of the fonts: {said}")
            })?
        }
    };
    let copy = own.join(FONT_INDEX);
    let directory = copy.parent().context("the index has no directory")?;
    fs::create_dir_all(directory)?;
    let current = fs::read(&index.0)?;
    if fs::read(&copy).ok().as_ref() != Some(&current) {
        // What luaotfload has found with the previous index may be wrong now.
        for name in ["luaotfload-lookup-cache.lua", "luaotfload-lookup-cache.luc"] {
            let _ = fs::remove_file(directory.join(name));
        }
        replace(&copy, &current)?;
    }
    let caches = std::iter::once(&own).chain(&caches);
    let variables = vec![(
        "TEXMFCACHE",
        caches
            .map(|path| to_guest(path))
            .collect::<Vec<_>>()
            .join(":"),
    )];
    Ok((variables, vec![index]))
}

/// The TeX Live that a program belongs to.
struct Installation {
    program: &'static str,
    /// Directory of its programs.
    programs: Utf8PathBuf,
    kpsewhich: PathBuf,
}

impl Installation {
    fn of(recipe: &Recipe, programs: Utf8PathBuf) -> Result<Self> {
        let mut installation = Self {
            program: recipe.program,
            programs,
            kpsewhich: PathBuf::new(),
        };
        installation.kpsewhich = installation.find("kpsewhich")?;
        Ok(installation)
    }

    fn find(&self, name: &str) -> Result<PathBuf> {
        which::which_in(name, Some(&self.programs), &self.programs)
            .or_else(|_| which::which(name))
            .with_context(|| format!("`{name}` is not installed"))
    }

    fn ask(&self, arguments: &[&str]) -> Result<String> {
        let output = std::process::Command::new(&self.kpsewhich)
            .args(["-progname", self.program])
            .args(arguments)
            .output()?;
        String::from_utf8(output.stdout).context("paths of TeX Live are not UTF-8")
    }

    fn variable(&self, name: &str) -> Result<String> {
        let value = self.ask(&["-var-value", name])?.trim().to_owned();
        if value.is_empty() {
            bail!("TeX Live does not know `{name}`");
        }
        Ok(value)
    }

    /// The directories of `texmf.cnf`, as the installed TeX Live finds them.
    fn configuration_path(&self) -> Result<String> {
        let found = self.ask(&["-all", "texmf.cnf"])?;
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
            // Names are the same in any case on Windows, which itself writes `Path`.
            let is_path = cfg!(windows) && name.eq_ignore_ascii_case("PATH");
            (if is_path { "PATH".into() } else { name }, value)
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

pub type Inputs = Vec<(Utf8PathBuf, (u64, u64))>;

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
    let mut environment = environment.to_vec();
    environment.push(("LATEXD_DIRECTORY".into(), to_guest(&directory)));
    let files = Files::new(&directory, &directory.join("images"), Arc::default());
    let (status, Host { files, said, .. }) = run_once(
        runtime,
        linked,
        files,
        arguments,
        environment,
        0,
        None,
        &Arc::default(),
    )?;
    let output = |name: &str| files.output(&format!("{}/{name}", to_guest(&directory)));
    let format = format!("{}.fmt", recipe.program);
    let Some(format) = output(&format).filter(|_| status == 0) else {
        let said = said.unwrap_or_default();
        let said = &said[said.len().saturating_sub(ERROR_BYTES)..];
        bail!(
            "its format cannot be created (status {status}): {}",
            String::from_utf8_lossy(said).trim()
        );
    };
    format
        .store(target)
        .with_context(|| format!("failed to write {target}"))?;
    let mut inputs = files
        .installed_files()
        // They only tell which files exist, and change with every package that is installed.
        .filter(|(path, _)| path.file_name() != Some("ls-R") && !is_font_cache(path))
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
    fn an_engine_runs_when_its_compiled_form_cannot_be_kept() {
        let directory = tempfile::tempdir().unwrap();
        let taken = Utf8PathBuf::from_path_buf(directory.path().join("taken")).unwrap();
        fs::create_dir_all(taken.join("folder")).unwrap();
        let smallest = b"\0asm\x01\0\0\0";
        assert!(replace(&taken, smallest).is_err());
        assert!(compile(runtime().unwrap(), smallest, &taken).is_ok());
    }

    #[test]
    fn engines_are_prepared_one_after_another() {
        let directory = tempfile::tempdir().unwrap();
        let path = Utf8PathBuf::from_path_buf(directory.path().join("lock")).unwrap();
        let first = alone(&path).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| sender.send(alone(&path).is_some()).unwrap());
            let early = receiver.recv_timeout(std::time::Duration::from_millis(100));
            assert!(early.is_err());
            drop(first);
            assert!(receiver.recv().unwrap());
        });
    }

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
