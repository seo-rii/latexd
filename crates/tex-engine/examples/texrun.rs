//! Runs the engine like a command line TeX, for comparison with pdfTeX and XeTeX.
//!
//! `texrun [--ini] [--fmt FILE] [--dir DIR] [--out DIR] [--epoch SECONDS]
//! [--program pdftex|xetex|luatex|dvipdfmx] [--lua-bare] [--lua-large-modules] [--xdv] [--] LINE...`
//!
//! `LINE` is the first line of input, such as `story` or `\input plain \dump`. A format
//! knows its program, so `--program` is for `--ini`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine, Program};

fn main() -> ExitCode {
    // `\expandafter` chains and nested boxes recurse on the native stack.
    let worker = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(run)
        .expect("a thread can be started");
    worker.join().unwrap_or(ExitCode::FAILURE)
}

fn run() -> ExitCode {
    let mut config = Config::default();
    let (mut format, mut dir, mut out) = (None, PathBuf::from("."), PathBuf::from("."));
    let mut line = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_default();
        match arg.as_str() {
            "--ini" => config.ini = true,
            "--fmt" => format = Some(PathBuf::from(value())),
            "--dir" => dir = value().into(),
            "--out" => out = value().into(),
            "--epoch" => config.epoch_seconds = value().parse().unwrap_or(0),
            "--program" => {
                let program = value();
                config.dvipdfmx = program == "dvipdfmx";
                config.program = match program.as_str() {
                    "pdftex" | "dvipdfmx" => Program::PdfTex,
                    "xetex" => Program::XeTex,
                    #[cfg(feature = "luatex")]
                    "luatex" => Program::LuaTex,
                    other => {
                        eprintln!("unknown program {other}");
                        return ExitCode::FAILURE;
                    }
                };
            }
            #[cfg(feature = "luatex")]
            "--lua-bare" => config.lua_bare = true,
            #[cfg(feature = "luatex")]
            "--lua-large-modules" => config.lua_large_modules = true,
            "--xdv" => config.xdv = true,
            "--job" => config.job_name = Some(value()),
            "--" => line.extend(args.by_ref()),
            _ => line.push(arg),
        }
    }
    let host = Box::new(NativeHost::new(dir, Arc::new(Texmf::discover())));
    let start = std::time::Instant::now();
    let mut engine = match format {
        Some(path) => {
            let data = std::fs::read(&path).expect("the format file can be read");
            match Engine::from_format(config, Some(host), &data) {
                Ok(engine) => engine,
                Err(error) => {
                    eprintln!("{}: {error}", path.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        None => Engine::initex(config, Some(host)),
    };
    let loaded = start.elapsed();
    let history = engine.run(&line.join(" "));
    let job = engine.job_name_text();
    std::fs::create_dir_all(&out).expect("the output directory can be made");
    let write = |name: &str, data: &[u8]| {
        let path = out.join(name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(&path, data) {
            eprintln!("{}: {error}", path.display());
        }
    };
    write(&format!("{job}.log"), &engine.log_file);
    if !engine.ship.dvi.is_empty() {
        let xetex = engine.config.program == Program::XeTex;
        let extension = if xetex { "xdv" } else { "dvi" };
        write(&format!("{job}.{extension}"), &engine.ship.dvi);
    }
    for (name, data) in &engine.outputs {
        write(name, data);
    }
    eprintln!(
        "start {:.3} s, run {:.3} s, history {history}",
        loaded.as_secs_f64(),
        (start.elapsed() - loaded).as_secs_f64()
    );
    if history <= 1 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
