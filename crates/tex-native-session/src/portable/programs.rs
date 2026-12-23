//! Runs the program that converts PostScript figures, for which TeX Live allows a document to ask, and
//! Ghostscript for xdvipdfmx. For all others, the installed program takes over the run.

use std::{
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use camino::{Utf8Path, Utf8PathBuf};

use super::{Stop, files::Files};
use crate::platform::{to_guest, to_host};

/// What may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    /// For TeX.
    Repstopdf,
    /// For xdvipdfmx.
    Ghostscript,
}

pub struct Programs {
    allowed: Allowed,
    directory: Utf8PathBuf,
    epoch: u64,
    stop: Arc<Stop>,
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
            count: 0,
        }
    }

    /// What `system` returns in C, or -1 if somebody else has to run the command.
    pub fn run(&mut self, command: &str, files: &mut Files) -> anyhow::Result<i32> {
        let parsed = match self.allowed {
            Allowed::Repstopdf => conversion(command).map(|arguments| Call {
                program: "repstopdf".into(),
                arguments: arguments.into(),
                files: None,
            }),
            Allowed::Ghostscript => ghostscript(command),
        };
        let Some(Call {
            program,
            arguments,
            files: named,
        }) = parsed
        else {
            return Ok(-1);
        };
        // Like the outputs of the engine, those of the program do not appear after a run was stopped.
        let storing = self.stop.storing.lock();
        self.stop.check().map_err(anyhow::Error::msg)?;
        match named {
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
        let child = Command::new(&program)
            .args(&arguments)
            .current_dir(&self.directory)
            .env("SOURCE_DATE_EPOCH", self.epoch.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return Ok(-1);
        };
        self.count += 1;
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .with_context(|| format!("`{program}` was lost"))?
            {
                break status;
            }
            if let Err(error) = self.stop.check() {
                let _ = child.kill();
                let _ = child.wait();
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

/// The arguments of `repstopdf --outfile=<PDF> <figure>`. The engine has put quotes around them.
fn conversion(command: &str) -> Option<[String; 2]> {
    match <[String; 3]>::try_from(words(command)?) {
        Ok([program, target, figure])
            if program == "repstopdf"
                && target.starts_with("--outfile=")
                && !figure.starts_with('-') =>
        {
            Some([target, figure])
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_conversions_of_figures_are_run() {
        let arguments = |command| conversion(command).map(|words| words.join("|"));
        assert_eq!(
            arguments("repstopdf --outfile='a b-eps-converted-to.pdf' 'a b.eps'").as_deref(),
            Some("--outfile=a b-eps-converted-to.pdf|a b.eps")
        );
        assert_eq!(
            arguments("'repstopdf' \"--outfile=a.pdf\"  a.eps").as_deref(),
            Some("--outfile=a.pdf|a.eps")
        );
        for command in [
            "repstopdf --outfile=a.pdf --gscmd=other",
            "repstopdf --outfile=a.pdf a.eps more",
            "repstopdf --outfile=a.pdf 'a.eps",
            "makeindex --outfile=a.pdf a.eps",
            "",
        ] {
            assert_eq!(arguments(command), None, "{command}");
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
