//! Edits a document at random places and compares each repeated run of one session
//! with a clean run.
//!
//! `editrun --fmt FILE [--dir DIR] [--edits N] [--typing KEYS] [--seed N] [--unbroken]
//! MAIN.tex`
//!
//! The directory is not changed. Prints one line for each edit, with the time from
//! the edit to its first new page and to the last page, and fails if a run differs.
//! With `--unbroken`, transcripts have long lines, as in the daemon.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tex_engine::host::{FileKind, Host, HostFile};
use tex_engine::random::Random;
use tex_engine::session::{Outcome, Session, SessionOptions};
use tex_engine::texmf::{NativeHost, Texmf};
use tex_engine::{Config, Engine};

type Edited = Arc<Mutex<Option<(String, Arc<[u8]>)>>>;

/// The files on disk, except for the edited one.
struct WithEditedFile {
    host: NativeHost,
    edited: Edited,
}

impl Host for WithEditedFile {
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile> {
        let mut file = self.host.read(name, kind)?;
        let edited = self.edited.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((path, data)) = &*edited
            && *path == *file.path
        {
            file.data = data.clone();
        }
        Some(file)
    }

    fn modified(&mut self, name: &str) -> Option<i64> {
        self.host.modified(name)
    }
}

struct Documents {
    format: Vec<u8>,
    dir: PathBuf,
    texmf: Arc<Texmf>,
    edited: Edited,
    main: String,
    unbroken: bool,
}

impl Documents {
    fn session(&self) -> Session {
        let mut config = Config {
            epoch_seconds: 1_000_000_000,
            ..Config::default()
        };
        if self.unbroken {
            config.max_print_line = 100_000;
        }
        let host = WithEditedFile {
            host: NativeHost::new(&self.dir, self.texmf.clone()),
            edited: self.edited.clone(),
        };
        let options = SessionOptions {
            // The files settle in a different number of runs.
            passes: 12,
            ..SessionOptions::default()
        };
        let format = Some(&*self.format);
        Session::new(config, format, Box::new(host), &self.main, options)
            .expect("the format fits the engine")
    }
}

/// Everything that a run leaves behind.
#[derive(PartialEq, Eq)]
struct Trace {
    pages: Vec<String>,
    /// The source position of every character.
    places: Vec<Vec<Option<(String, u32)>>>,
    log: String,
    files: Vec<(String, Arc<[u8]>)>,
}

impl Trace {
    fn of(engine: &mut Engine) -> Self {
        let all: Vec<usize> = (0..engine.pdf.pages.len()).collect();
        let log = String::from_utf8_lossy(&engine.log_file);
        // The statistics count strings and memory of earlier runs as well.
        let log = log.split("Here is how much of TeX's memory").next();
        let log = log.unwrap_or_default().to_owned();
        let place = |origin: u32| {
            let (file, at) = engine.origins.resolve(origin)?;
            let path = file.path.strip_prefix("./").unwrap_or(&file.path);
            // Nobody looks for a place in a file that the job wrote.
            let own = engine.outputs.iter().any(|(name, _)| name == path);
            Some((path.to_owned(), if own { 0 } else { at }))
        };
        let pages = engine.pdf.pages.iter();
        let places = pages
            .map(|page| page.chars.iter().map(|c| place(c.origin)).collect())
            .collect();
        Self {
            places,
            pages: engine.page_digests(&all),
            log,
            files: engine
                .outputs
                .iter()
                .map(|(name, data)| (name.clone(), data.clone()))
                .collect(),
        }
    }

    fn difference(&self, clean: &Self) -> Option<String> {
        if self.pages.len() != clean.pages.len() {
            let (ours, theirs) = (self.pages.len(), clean.pages.len());
            return Some(format!("{ours} pages instead of {theirs}"));
        }
        let mut pages = self.pages.iter().zip(&clean.pages);
        if let Some(page) = pages.position(|(one, two)| one != two) {
            return Some(format!("page {}", page + 1));
        }
        for (index, (one, two)) in self.places.iter().zip(&clean.places).enumerate() {
            if let Some((one, two)) = one.iter().zip(two).find(|(one, two)| one != two) {
                let page = index + 1;
                return Some(format!("place on page {page}: {one:?} instead of {two:?}"));
            }
        }
        if self.files != clean.files {
            let same: BTreeSet<_> = clean.files.iter().collect();
            let names: Vec<&String> = self
                .files
                .iter()
                .filter(|file| !same.contains(file))
                .map(|(name, _)| name)
                .collect();
            return Some(format!("files {names:?}"));
        }
        let mut lines = self.log.lines().zip(clean.log.lines());
        if let Some((one, two)) = lines.find(|(one, two)| one != two) {
            return Some(format!("log: {one:?} instead of {two:?}"));
        }
        (self.log != clean.log).then(|| "length of the log".to_owned())
    }
}

/// Starts of words in running text: not in a formula, a table or an argument.
fn places(text: &str) -> Vec<usize> {
    let mut start = match text.find("\\begin{document}") {
        Some(start) => start,
        // A file with definitions, or else a part of the text.
        None if text.contains("\\def\\") || text.contains("command{") => return Vec::new(),
        None => 0,
    };
    let mut places = Vec::new();
    start += text[start..].find('\n').map_or(0, |end| end + 1);
    for line in text[start..].split_inclusive('\n') {
        let special = |c: char| "\\%&}".contains(c);
        if line.len() > 30 && !line.trim_start().starts_with(special) && !line.contains('&') {
            let (mut depth, mut formula, mut last) = (0, false, '\\');
            for (at, c) in line.char_indices() {
                match c {
                    '{' | '[' => depth += 1,
                    '}' | ']' => depth -= 1,
                    '$' => formula = !formula,
                    '%' => break,
                    _ => {}
                }
                let word = last == ' ' && c.is_ascii_alphabetic();
                if word && depth == 0 && !formula {
                    places.push(start + at);
                }
                last = c;
            }
        }
        start += line.len();
    }
    places
}

/// Citations and references with one plain argument.
fn references(text: &str) -> Vec<&str> {
    let commands = ["\\cite{", "\\citep{", "\\citet{", "\\ref{", "\\eqref{"];
    let found = commands.iter().flat_map(|command| {
        text.match_indices(command).filter_map(|(at, _)| {
            let end = at + text[at..].find('}')? + 1;
            let argument = &text[at + command.len()..end];
            let plain = !argument.contains(['\\', '#', '{', '\n', '%']);
            plain.then_some(&text[at..end])
        })
    });
    found.collect()
}

fn change(text: &str, random: &mut Random) -> Option<(usize, &'static str, String)> {
    let places = places(text);
    let count = i32::try_from(places.len())
        .ok()
        .filter(|&count| count > 0)?;
    let at = places[random.uniform(count).unsigned_abs() as usize % places.len()];
    let (before, after) = text.split_at(at);
    let word = after.find([' ', '\r', '\n']).map_or(0, |end| end + 1);
    let known = references(text);
    let (what, new) = match random.uniform(9) {
        0 | 1 => ("insert", format!("{before}another {after}")),
        2 => ("delete", format!("{before}{}", &after[word..])),
        3 => ("paragraph", format!("{before}\n\n{after}")),
        4 => ("formula", format!("{before}$x^2_i$ {after}")),
        5 => ("new line", format!("{before}\n{after}")),
        6 => (
            "join lines",
            format!("{before}{}", after.replacen('\n', " ", 1)),
        ),
        7 if !known.is_empty() => {
            let count = i32::try_from(known.len()).unwrap_or(1);
            let again = known[random.uniform(count).unsigned_abs() as usize % known.len()];
            ("reference", format!("{before}{again} {after}"))
        }
        _ => ("error", format!("{before}\\unknowncommand {after}")),
    };
    Some((at, what, new))
}

fn run(session: &mut Session) -> (Outcome, f64, f64) {
    let start = Instant::now();
    let mut first = None;
    let outcome = session.run(&mut |_| {
        first.get_or_insert_with(|| start.elapsed());
    });
    let all = start.elapsed();
    let first = first.unwrap_or(all).as_secs_f64();
    (outcome, first, all.as_secs_f64())
}

fn report(outcome: &Outcome, first: f64, all: f64) {
    print!(" first {first:.3} all {all:.3}");
    for pass in &outcome.passes {
        let (reused, kept) = (pass.reused_pages, pass.kept_pages);
        print!(" [{} pages, {reused} + {kept}", pass.pages);
        if let Some(mismatch) = pass.mismatch {
            print!(", {mismatch}");
        }
        print!("]");
    }
    println!();
}

fn check() -> ExitCode {
    let (mut format, mut dir) = (PathBuf::new(), PathBuf::from("."));
    let (mut edits, mut seed, mut typing, mut main) = (10, 1, 1, String::new());
    let mut unbroken = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_default();
        match arg.as_str() {
            "--fmt" => format = value().into(),
            "--dir" => dir = value().into(),
            "--edits" => edits = value().parse().expect("a number"),
            "--typing" => typing = value().parse().expect("a number"),
            "--seed" => seed = value().parse().expect("a number"),
            "--unbroken" => unbroken = true,
            _ => main = arg,
        }
    }
    let format = std::fs::read(format).expect("the format file can be read");
    let documents = Documents {
        format,
        dir,
        texmf: Arc::new(Texmf::discover()),
        edited: Edited::default(),
        main,
        unbroken,
    };
    let mut random = Random::new(seed);
    let mut session = documents.session();
    let (outcome, _, clean) = run(&mut session);
    let pages = session.engine().pdf.pages.len();
    println!("start: {pages} pages, {clean:.3} s, {outcome:?}");

    // The files of the project with running text.
    let mut files: Vec<(String, Arc<[u8]>)> = Vec::new();
    for record in &session.engine().reads {
        let name = record.name.strip_prefix("./").unwrap_or(&record.name);
        let path = [name.to_owned(), format!("{name}.tex")]
            .into_iter()
            .find(|path| documents.dir.join(path).is_file());
        if let (Some(path), Some(data)) = (path, &record.data)
            && [".tex", ".ltx", ".bbl"]
                .iter()
                .any(|end| path.ends_with(end))
            && files.iter().all(|(other, _)| *other != path)
            && std::str::from_utf8(data).is_ok_and(|text| !places(text).is_empty())
        {
            files.push((path, data.clone()));
        }
    }
    if files.is_empty() {
        println!("no text to edit");
        return ExitCode::SUCCESS;
    }
    let mut failed = 0;
    for edit in 1..=edits {
        let count = i32::try_from(files.len()).unwrap_or(1);
        let index = random.uniform(count).unsigned_abs() as usize % files.len();
        let (path, data) = files[index].clone();
        let text = String::from_utf8_lossy(&data);
        let Some((at, what, new)) = change(&text, &mut random) else {
            continue;
        };
        let new: Arc<[u8]> = new.into_bytes().into();
        // An edit stays, but an error is taken back with the next one.
        if what != "error" {
            files[index].1 = new.clone();
        }
        let set = |new: Arc<[u8]>| {
            let edited = documents.edited.lock();
            *edited.unwrap_or_else(PoisonError::into_inner) = Some((path.clone(), new));
        };
        set(new.clone());
        // Before the run, so that one that does not end is known.
        eprintln!("{edit} {what} {path}:{at}");
        print!("{edit} {what} {path}:{at}");
        let (outcome, first, all) = run(&mut session);
        report(&outcome, first, all);
        // The next keys go to the same place.
        let mut settled = outcome.settled;
        for key in 0..typing {
            let new = [&new[..at], &b"text, and "[..key + 1], &new[at..]].concat();
            set(new.into());
            let (outcome, first, all) = run(&mut session);
            print!("   next key");
            report(&outcome, first, all);
            settled = outcome.settled;
        }
        let ours = Trace::of(session.engine_mut());
        let mut fresh = documents.session();
        let (expected, _, clean) = run(&mut fresh);
        let theirs = Trace::of(fresh.engine_mut());
        let difference = ours.difference(&theirs);
        println!(
            "   clean {clean:.3} settled {settled} {} {}",
            expected.settled,
            difference.as_deref().unwrap_or("equal"),
        );
        failed += usize::from(difference.is_some());
    }
    println!("{failed} of {edits} edits differ");
    match failed {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn main() -> ExitCode {
    let worker = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(check)
        .expect("a thread can be started");
    worker.join().unwrap_or(ExitCode::FAILURE)
}
