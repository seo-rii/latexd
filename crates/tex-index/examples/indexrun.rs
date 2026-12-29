//! Runs the crate like the program `makeindex`, for comparison with it.
//!
//! The options are those of `makeindex`. Styles are found in the current directory and then
//! in the directories of `INDEXSTYLE`, without their subdirectories.

use std::io::{Read, Write};
use std::process::ExitCode;

use tex_index::{Command, File, FileKind, Files, Limits, USAGE, run};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let result = Command::parse(arguments.iter().map(String::as_str)).and_then(make);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn make(command: Command) -> Result<(), String> {
    let mut stdin = Vec::new();
    let mut inputs = Vec::new();
    for name in &command.inputs {
        inputs.push(input_name(name)?);
    }
    let base = inputs.first().map(|name| {
        let end = name.rfind('.').filter(|&dot| !name[dot..].contains('/'));
        name[..end.unwrap_or(name.len())].to_owned()
    });
    let name = |given: Option<String>, extension: &str, stream: &str| match (given, &base) {
        (Some(name), _) => name,
        (None, Some(base)) => format!("{base}.{extension}"),
        (None, None) => stream.to_owned(),
    };
    let output = name(command.output, "ind", "stdout");
    let transcript = name(command.transcript, "ilg", "stderr");
    if command.stdin || inputs.is_empty() {
        let read = std::io::stdin().read_to_end(&mut stdin);
        read.map_err(|error| error.to_string())?;
        inputs.push("stdin".to_owned());
    }
    let files = Files {
        inputs,
        output,
        transcript,
    };
    let start = std::time::Instant::now();
    let result = run(
        &files,
        &command.options,
        Limits::default(),
        &mut |name, kind| find(name, kind, &stdin),
    );
    let time = start.elapsed();
    if !command.quiet && files.transcript != "stderr" {
        eprintln!("{:.1} ms", time.as_secs_f64() * 1000.0);
    }
    write(&files.output, &result.ind)?;
    write(&files.transcript, &result.ilg)?;
    match result.status() {
        0 => Ok(()),
        _ => Err(result
            .messages
            .last()
            .map_or_else(String::new, |last| last.text.clone())),
    }
}

fn input_name(name: &str) -> Result<String, String> {
    let is_file = |name: &str| std::path::Path::new(name).is_file();
    if is_file(name) {
        return Ok(name.to_owned());
    }
    let has_extension = name
        .rsplit('/')
        .next()
        .is_some_and(|base| base.contains('.'));
    if has_extension {
        return Err(format!("Input index file {name} not found."));
    }
    let full = format!("{name}.idx");
    match is_file(&full) {
        true => Ok(full),
        false => Err(format!("Couldn't find input index file {name} nor {full}.")),
    }
}

fn find(name: &str, kind: FileKind, stdin: &[u8]) -> Option<File> {
    if kind == FileKind::Index && name == "stdin" {
        return Some(File {
            path: name.to_owned(),
            data: stdin.into(),
        });
    }
    let folders = match kind {
        FileKind::Style => std::env::var("INDEXSTYLE").unwrap_or(".".to_owned()),
        _ => String::new(),
    };
    folders.split(':').find_map(|folder| {
        let path = match folder {
            "" => name.to_owned(),
            _ => format!("{folder}/{name}"),
        };
        let data = std::fs::read(&path).ok()?;
        Some(File {
            path,
            data: data.into(),
        })
    })
}

fn write(name: &str, data: &[u8]) -> Result<(), String> {
    match name {
        "stdout" => std::io::stdout().write_all(data),
        "stderr" => std::io::stderr().write_all(data),
        _ => std::fs::write(name, data),
    }
    .map_err(|error| format!("Can't create output index file {name}: {error}"))
}
