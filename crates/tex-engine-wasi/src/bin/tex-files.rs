//! Prepares the TeX files for the browser: `web/scripts/build-tex-files.mjs` runs
//! this program and packs what it lists.
//!
//! `tex-files --out DIR [--tree DIR]... [--document FILE]...`
//!
//! It writes `latex.fmt`, the LaTeX format, and `files.json`: all files of the trees
//! by kind, in the order in which the engine looks for them, and those that the given
//! documents have asked for. Trees in a home directory are only used when they are
//! named with `--tree`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tex_engine::session::{Session, SessionOptions};
use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, FileKind, Host, HostFile};
use tex_engine_wasi::files::kind_name;

const STACK_BYTES: usize = 256 << 20;
/// Kinds that a document can ask for. Images are found like TeX input.
const KINDS: [FileKind; 11] = [
    FileKind::Tex,
    FileKind::Tfm,
    FileKind::VirtualFont,
    FileKind::FontMap,
    FileKind::Encoding,
    FileKind::Type1,
    FileKind::TrueType,
    FileKind::Bitmap,
    FileKind::Bst,
    FileKind::Bib,
    FileKind::IndexStyle,
];

#[derive(Serialize)]
struct Listing {
    format_key: String,
    /// Kind, name inside of its tree, path.
    files: Vec<(&'static str, String, PathBuf)>,
    /// Paths of the files that the documents have asked for.
    asked: BTreeSet<PathBuf>,
}

struct Options {
    out: PathBuf,
    trees: Vec<PathBuf>,
    documents: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let worker = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(|| options().and_then(|options| run(&options)))
        .map_err(|error| error.to_string());
    let result = worker.and_then(|worker| match worker.join() {
        Ok(result) => result,
        Err(_) => Err("the engine stopped unexpectedly".to_owned()),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tex-files: {error}");
            ExitCode::FAILURE
        }
    }
}

fn options() -> Result<Options, String> {
    let (mut out, mut trees, mut documents) = (None, Vec::new(), Vec::new());
    let mut args = std::env::args_os().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().map(PathBuf::from);
        let value = value.ok_or_else(|| format!("{} needs a value", name.display()))?;
        match name.to_str() {
            Some("--out") => out = Some(value),
            Some("--tree") => trees.push(value),
            Some("--document") => documents.push(value),
            _ => return Err(format!("unknown option {}", name.display())),
        }
    }
    Ok(Options {
        out: out.ok_or("--out DIR is missing")?,
        trees,
        documents,
    })
}

fn run(options: &Options) -> Result<(), String> {
    let texmf = Arc::new(match options.trees.is_empty() {
        true => Texmf::installed(),
        false => Texmf::open(options.trees.iter().cloned()),
    });
    if texmf.is_empty() {
        return Err("no TeX tree found; install TeX Live or name one with --tree".to_owned());
    }
    let format = make_format(&texmf, &options.out)?;
    let mut listing = Listing {
        format_key: Engine::format_key(),
        files: Vec::new(),
        asked: BTreeSet::new(),
    };
    for kind in KINDS {
        let files = texmf.list(kind).into_iter();
        listing
            .files
            .extend(files.map(|(name, path)| (kind_name(kind), name, path)));
    }
    for document in &options.documents {
        listing.asked.extend(typeset(document, &format, &texmf)?);
    }
    let text = serde_json::to_vec(&listing).map_err(|error| error.to_string())?;
    write(&options.out.join("files.json"), &text)?;
    write(&options.out.join("latex.fmt"), &format)
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|error| format!("{}: {error}", path.display()))
}

fn make_format(texmf: &Arc<Texmf>, out: &Path) -> Result<Arc<[u8]>, String> {
    let config = Config {
        ini: true,
        ..Config::default()
    };
    // The directory does not exist, so all files come from the trees.
    let host = NativeHost::new(out.join("no-project"), texmf.clone());
    let mut engine = Engine::initex(config, Some(Box::new(host)));
    engine.run("pdflatex.ini");
    let format = engine.outputs.get("pdflatex.fmt").cloned();
    format.ok_or_else(|| {
        let error = engine.errors.first().map(|error| error.message.as_str());
        format!(
            "the LaTeX format could not be made: {}",
            error.unwrap_or("pdflatex.ini did not make one")
        )
    })
}

/// Remembers the files of the trees that a document gets.
struct Recorder {
    host: NativeHost,
    texmf: Arc<Texmf>,
    directory: PathBuf,
    asked: Arc<Mutex<BTreeSet<PathBuf>>>,
}

impl Recorder {
    fn remember(&self, path: PathBuf) {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.insert(path);
    }
}

impl Host for Recorder {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        if kind == FileKind::Bitmap {
            // We only need the name for the bundle. Reading a stale ls-R entry
            // through NativeHost could start mktexpk even after a successful lookup.
            let gf = name.strip_suffix("pk").map(|base| format!("{base}gf"));
            for candidate in std::iter::once(name).chain(gf.as_deref()) {
                if self.directory.join(candidate).is_file() {
                    break;
                }
                if let Some(path) = self.texmf.find(candidate, kind)
                    && path.is_file()
                {
                    self.remember(path);
                    break;
                }
            }
            return None;
        }
        let file = self.host.read(name, kind)?;
        if let Some(path) = self.texmf.find(name, kind)
            && path.as_os_str() == &*file.path
        {
            self.remember(path);
        }
        Some(file)
    }
}

fn typeset(
    document: &Path,
    format: &[u8],
    texmf: &Arc<Texmf>,
) -> Result<BTreeSet<PathBuf>, String> {
    let shown = document.display();
    let directory = document.parent().unwrap_or(Path::new("."));
    let name = document.file_name().and_then(|name| name.to_str());
    let name = name.ok_or_else(|| format!("{shown}: not a file name"))?;
    if !document.is_file() {
        return Err(format!("{shown}: no such file"));
    }
    let asked = Arc::<Mutex<BTreeSet<PathBuf>>>::default();
    let host = Recorder {
        host: NativeHost::new(directory, texmf.clone()),
        texmf: texmf.clone(),
        directory: directory.to_owned(),
        asked: asked.clone(),
    };
    let options = SessionOptions::default();
    let mut session = Session::new(
        Config::default(),
        Some(format),
        Box::new(host),
        name,
        options,
    )?;
    session.run(&mut |_| {});
    let engine = session.engine_mut();
    if engine.pdf.pages.is_empty() {
        let error = engine.errors.first().map(|error| error.message.as_str());
        return Err(format!("{shown}: no pages: {}", error.unwrap_or_default()));
    }
    // Font programs are only read for the PDF file.
    engine.write_pdf_file();
    Ok(std::mem::take(
        &mut *asked.lock().unwrap_or_else(PoisonError::into_inner),
    ))
}
