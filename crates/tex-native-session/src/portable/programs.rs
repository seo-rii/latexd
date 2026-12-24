//! Runs the programs for which TeX Live allows every document to ask, and Ghostscript for xdvipdfmx. For
//! all others, the installed program takes over the run, unless the user has allowed the document to
//! run any command.

use std::{
    fs,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use camino::{Utf8Path, Utf8PathBuf};

use super::{Stop, files::Files};
use crate::platform::{self, to_guest, to_host};

/// What may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    /// For TeX, which has already looked at the command.
    Harmless,
    /// For xdvipdfmx.
    Ghostscript,
    /// For a document that the user trusts.
    Everything,
}

/// Those in `shell_escape_commands` of TeX Live. The engine compares a command with that list as it is
/// installed, and quotes all arguments.
const HARMLESS: [&str; 13] = [
    "bibtex",
    "bibtex8",
    "extractbb",
    "gregorio",
    "kpsewhich",
    "l3sys-query",
    "latexminted",
    "makeindex",
    "memoize-extract.pl",
    "memoize-extract.py",
    "repstopdf",
    "r-mpost",
    "texosquery-jre8",
];

pub struct Programs {
    allowed: Allowed,
    directory: Utf8PathBuf,
    epoch: u64,
    stop: Arc<Stop>,
    /// Where the programs of TeX Live are.
    pub installation: Option<Utf8PathBuf>,
    /// How many have run.
    pub count: usize,
}

impl Programs {
    pub(super) fn new(
        allowed: Allowed,
        directory: &Utf8Path,
        epoch: u64,
        stop: &Arc<Stop>,
    ) -> Self {
        Self {
            allowed,
            directory: directory.to_owned(),
            epoch,
            stop: stop.clone(),
            installation: None,
            count: 0,
        }
    }

    /// What `system` returns in C, or -1 if somebody else has to run the command.
    pub fn run(&mut self, command: &str, files: &mut Files) -> anyhow::Result<i32> {
        // `popen` puts the name of a file for what the command prints before it.
        let (output, command) = match command.strip_prefix('\u{1}') {
            None => (None, command),
            Some(rest) => match rest.split_once('\u{1}') {
                Some((name, command)) if self.allowed != Allowed::Ghostscript => {
                    (Some(self.directory.join(name)), command)
                }
                _ => return Ok(-1),
            },
        };
        if command.starts_with("mktex") {
            // The installed engine makes a missing font, and later runs find it.
            return Ok(-1);
        }
        let call = match self.allowed {
            Allowed::Harmless => harmless(command),
            Allowed::Ghostscript => ghostscript(command),
            Allowed::Everything => None,
        };
        let mut process = match &call {
            Some(call) => {
                let own = self.installation.as_ref().and_then(|directory| {
                    which::which_in(&call.program, Some(directory), directory).ok()
                });
                let mut process = Command::new(own.unwrap_or_else(|| call.program.clone().into()));
                process.args(&call.arguments);
                process
            }
            None if self.allowed == Allowed::Everything => shell(command),
            None => return Ok(-1),
        };
        // Like the outputs of the engine, those of the program do not appear after a run was stopped.
        let storing = self.stop.storing.lock();
        self.stop.check().map_err(anyhow::Error::msg)?;
        match call.and_then(|call| call.files) {
            None if self.allowed == Allowed::Everything => files.before_command(command)?,
            None => files.before_program()?,
            Some(names) => {
                let directory = to_guest(&self.directory);
                let [input, output] = names.map(|name| match name.starts_with('/') {
                    true => name,
                    false => format!("{directory}/{name}"),
                });
                files.hand_over(&input, &output)?;
            }
        }
        let output = match output {
            Some(path) => Stdio::from(fs::File::create(path)?),
            None => Stdio::null(),
        };
        // Engines tell programs where they are, for example `latexminted`.
        if let Some(directory) = &self.installation {
            for (name, place) in [
                "SELFAUTOLOC",
                "SELFAUTODIR",
                "SELFAUTOPARENT",
                "SELFAUTOGRANDPARENT",
            ]
            .into_iter()
            .zip(directory.ancestors())
            {
                process.env(name, place);
            }
        }
        process
            .current_dir(&self.directory)
            .env("SOURCE_DATE_EPOCH", self.epoch.to_string())
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null());
        let Ok(mut child) = platform::spawn(&mut process) else {
            return Ok(-1);
        };
        self.count += 1;
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .with_context(|| format!("the program of `{command}` was lost"))?
            {
                break status;
            }
            if let Err(error) = self.stop.check() {
                platform::stop(&mut child);
                anyhow::bail!(error);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        drop(storing);
        Ok(status.code().unwrap_or(1) << 8)
    }
}

struct Call {
    program: String,
    arguments: Vec<String>,
    /// Its input and its output, if nothing else that the engine has written matters.
    files: Option<[String; 2]>,
}

/// The shell that `system` in C uses.
fn shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut shell = Command::new("cmd");
        // It takes only the outer quotes away.
        std::os::windows::process::CommandExt::raw_arg(&mut shell, format!("/S /C \"{command}\""));
        shell
    }
    #[cfg(not(windows))]
    {
        let mut shell = Command::new("sh");
        shell.args(["-c", command]);
        shell
    }
}

/// The words of a command, without the quotes around them.
fn words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = None::<String>;
    let mut quote = None;
    for character in command.chars() {
        match (character, quote) {
            (_, Some(open)) if character == open => quote = None,
            ('"' | '\'', None) => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            (' ', None) => words.extend(word.take()),
            _ => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// `rungs -dSAFER ... -sOutputFile=<PDF> -- <figure>`, as TeX Live has it in `dvipdfmx.cfg`. In older
/// versions, the end is `<figure> -c quit`, and Debian has `gs` instead of `rungs`.
fn ghostscript(command: &str) -> Option<Call> {
    const OUTPUT: &str = "-sOutputFile=";
    let mut arguments = words(command)?;
    if arguments.is_empty() {
        return None;
    }
    let program = arguments.remove(0);
    let (options, target, figure) = match arguments.as_mut_slice() {
        [options @ .., target, dashes, figure] if dashes == "--" => (options, target, figure),
        [options @ .., target, figure, next, last] if next == "-c" && last == "quit" => {
            (options, target, figure)
        }
        _ => return None,
    };
    let known = ["gs", "rungs", "gswin32c", "gswin64c"].contains(&program.as_str())
        && options.iter().any(|option| option == "-dSAFER")
        // Anything else would come from a strange name.
        && options.iter().all(|option| option.starts_with('-') && option != "--" && !option.starts_with(OUTPUT))
        && !figure.starts_with(['-', '@']);
    if !known {
        return None;
    }
    let files = [figure.clone(), target.strip_prefix(OUTPUT)?.to_owned()];
    *figure = to_host(&files[0]).into();
    *target = format!("{OUTPUT}{}", to_host(&files[1]));
    Some(Call {
        program,
        arguments,
        files: Some(files),
    })
}

/// A program that TeX Live allows. The engine has put quotes around its arguments.
fn harmless(command: &str) -> Option<Call> {
    let mut arguments = words(command)?;
    let known = arguments
        .first()
        .is_some_and(|program| HARMLESS.contains(&program.as_str()));
    known.then(|| Call {
        program: arguments.remove(0),
        arguments,
        files: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_can_only_start_what_tex_live_allows() {
        let words = |command| {
            harmless(command).map(|call| format!("{}|{}", call.program, call.arguments.join("|")))
        };
        assert_eq!(
            words("repstopdf --outfile='a b-eps-converted-to.pdf' 'a b.eps'").as_deref(),
            Some("repstopdf|--outfile=a b-eps-converted-to.pdf|a b.eps")
        );
        assert_eq!(
            words("'latexminted' 'highlight'  '; rm x' '>' \"y\"").as_deref(),
            Some("latexminted|highlight|; rm x|>|y")
        );
        for command in [
            "repstopdf --outfile=a.pdf 'a.eps",
            "./makeindex main",
            "/bin/makeindex main",
            "rm main.tex",
            "",
        ] {
            assert_eq!(words(command), None, "{command}");
        }
    }

    #[test]
    fn xdvipdfmx_only_starts_a_safe_ghostscript() {
        for end in ["'my figure.eps' -c quit", "-- 'my figure.eps'"] {
            let command =
                format!("rungs -q -dSAFER -sDEVICE=pdfwrite -sOutputFile='/tmp/a b' {end}");
            let call = ghostscript(&command).unwrap();
            assert_eq!(call.program, "rungs");
            assert_eq!(
                call.files,
                Some(["my figure.eps".to_owned(), "/tmp/a b".to_owned()])
            );
            assert_eq!(call.arguments[3], "-sOutputFile=/tmp/a b");
            assert!(call.arguments[4..].contains(&"my figure.eps".to_owned()));
        }
        for command in [
            "rungs -q -sOutputFile='/tmp/a' 'a.eps' -c quit",
            "rungs -q -sOutputFile='/tmp/a' -- 'a.eps'",
            "rungs -dSAFER -sOutputFile='/tmp/a' 'a' '-dNOSAFER' 'b.eps' -c quit",
            "rungs -dSAFER 'a' -sOutputFile='/tmp/a' 'a.eps' -c quit",
            "rungs -dSAFER -sOutputFile='/tmp/a' '-a' -sOutputFile='/tmp/b' 'a.eps' -c quit",
            "rungs -dSAFER 'a' -sOutputFile='/tmp/a' -- 'a.eps'",
            "rungs -dSAFER -- 'a' -sOutputFile='/tmp/a' -- 'a.eps'",
            "rungs -dSAFER -sOutputFile='/tmp/a' '-dNOSAFER' -c quit",
            "rungs -dSAFER -sOutputFile='/tmp/a' -- '-dNOSAFER'",
            "rungs -dSAFER -sOutputFile='/tmp/a' 'a.eps'; rm b -c quit",
            "rungs -dSAFER -sOutputFile='/tmp/a' 'a.eps' -c",
            "rungs -dSAFER -sOutputFile='/tmp/a' 'a.eps'",
            "convert -dSAFER -sOutputFile='/tmp/a' 'a.eps' -c quit",
            "gs",
            "",
        ] {
            assert!(ghostscript(command).is_none(), "{command}");
        }
    }
}
