//! Runs the program that converts PostScript figures, for which TeX Live allows a document to ask. For
//! all others, the installed engine takes over the run.

use std::{
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use camino::Utf8PathBuf;

use super::{Session, Stop, files::Files};

pub struct Programs {
    directory: Utf8PathBuf,
    epoch: u64,
    stop: Arc<Stop>,
    /// How many have run.
    pub count: usize,
}

impl Programs {
    pub(super) fn new(session: &Session, stop: &Arc<Stop>) -> Self {
        Self {
            directory: session.root.join(&session.directory),
            epoch: session.epoch,
            stop: stop.clone(),
            count: 0,
        }
    }

    /// What `system` returns in C, or -1 if somebody else has to run the command.
    pub fn run(&mut self, command: &str, files: &mut Files) -> anyhow::Result<i32> {
        let Some(arguments) = conversion(command) else {
            return Ok(-1);
        };
        // Like the outputs of the engine, those of the program do not appear after a run was stopped.
        let storing = self.stop.storing.lock();
        self.stop.check().map_err(anyhow::Error::msg)?;
        files.before_program()?;
        let child = Command::new("repstopdf")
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
            if let Some(status) = child.try_wait().context("`repstopdf` was lost")? {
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

/// The arguments of `repstopdf --outfile=<PDF> <figure>`. The engine has put quotes around them.
fn conversion(command: &str) -> Option<[String; 2]> {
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
    match <[String; 3]>::try_from(words) {
        Ok([program, target, figure])
            if quote.is_none()
                && program == "repstopdf"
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
}
