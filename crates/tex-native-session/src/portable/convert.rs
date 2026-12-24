//! Makes PDF from the output of XeTeX. The installed xdvipdfmx would compress all images again after
//! each edit. This one is compiled like the engines, and finds what it made of them before.

use std::{
    path::Path,
    sync::{Arc, mpsc::RecvTimeoutError, mpsc::channel},
    time::{Duration, Instant},
};

use anyhow::Context;
use camino::{Utf8Path, Utf8PathBuf};
use wasmtime::InstancePre;

use super::{
    Running, STACK_BYTES, Stop,
    files::{Files, InstalledFiles},
    prepare,
    programs::{Allowed, Programs},
    run_once,
    wasi::Host,
};
use crate::{
    figures::{Converted, LIFE},
    platform::to_guest,
    session::{Cancel, RunError},
};

/// The installed program says that differently, and then makes no PDF.
const FIGURE_FAILED: &[u8] = b"Image inclusion failed";

pub struct Converter {
    engine: wasmtime::Engine,
    linked: InstancePre<Host>,
    /// The installed program.
    program: String,
    environment: Vec<(String, String)>,
    installed: Arc<InstalledFiles>,
}

/// What stays the same in all runs of a session.
#[derive(Debug, Clone)]
pub struct Conversion {
    pub root: Utf8PathBuf,
    /// Absolute working directory.
    pub directory: Utf8PathBuf,
    /// Directory of compressed images.
    pub images: Utf8PathBuf,
    /// PostScript figures of earlier runs.
    pub figures: Converted,
    pub epoch: u64,
}

impl Converter {
    /// Reads and compiles `xdvipdfmx.wasm`, if it is next to the engine.
    pub(super) fn find(
        engine: &Path,
        cache: &Utf8Path,
        programs: &Utf8Path,
        environment: &[(String, String)],
    ) -> anyhow::Result<Option<Self>> {
        let source = engine.with_file_name("xdvipdfmx.wasm");
        if !source.is_file() {
            return Ok(None);
        }
        let program = which::which_in("xdvipdfmx", Some(programs), programs)
            .ok()
            .and_then(|path| Utf8PathBuf::from_path_buf(path).ok())
            .context("`xdvipdfmx` is not installed")?;
        let (engine, linked, _) = prepare::load(&source, cache)?;
        Ok(Some(Self {
            engine,
            linked,
            program: to_guest(&program),
            environment: environment.to_vec(),
            installed: Arc::default(),
        }))
    }

    /// Writes the PDF of `native` next to it. Returns whether that was possible here.
    pub fn convert(
        self: &Arc<Self>,
        conversion: &Conversion,
        native: &Utf8Path,
        deadline: Instant,
        cancel: &Cancel,
    ) -> Result<bool, RunError> {
        let running = Running {
            engine: self.engine.clone(),
            stop: Arc::default(),
        };
        let (sender, results) = channel();
        let thread = std::thread::Builder::new()
            .name("latexd-converter".into())
            .stack_size(STACK_BYTES + (8 << 20))
            .spawn({
                let (converter, conversion) = (self.clone(), conversion.clone());
                let (native, stop) = (native.to_owned(), running.stop.clone());
                move || {
                    let _ = sender.send(converter.run(&conversion, &native, &stop));
                }
            })
            .map_err(|error| RunError::Other(error.into()))?;
        let result = loop {
            match results.recv_timeout(Duration::from_millis(5)) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(anyhow::anyhow!("its thread has ended"));
                }
                Err(RecvTimeoutError::Timeout)
                    if !cancel.is_cancelled() && Instant::now() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    running.stop();
                    let _ = thread.join();
                    return if cancel.is_cancelled() {
                        Err(RunError::Cancelled)
                    } else {
                        Ok(false)
                    };
                }
            }
        };
        Ok(result.unwrap_or_else(|error| {
            tracing::warn!("xdvipdfmx for WebAssembly stopped: {error:#}");
            false
        }))
    }

    fn run(
        &self,
        conversion: &Conversion,
        native: &Utf8Path,
        stop: &Arc<Stop>,
    ) -> anyhow::Result<bool> {
        let pdf = native.with_extension("pdf");
        let lent = conversion.figures.lend()?;
        let folder = Utf8Path::from_path(lent.folder()).context("a temporary path is not UTF-8")?;
        let arguments = [
            self.program.as_str(),
            "-z",
            "1",
            "-C",
            "0x20",
            "-I",
            LIFE,
            "-o",
            &to_guest(&pdf),
            &to_guest(native),
        ];
        let directory = to_guest(&conversion.directory);
        let mut environment = self.environment.clone();
        for (name, value) in [
            ("LATEXD_DIRECTORY", directory.trim_end_matches('/')),
            ("LATEXD_PROGRAMS", "stop"),
            ("LATEXD_SESSION_PACKED", &to_guest(&conversion.images)),
            ("SOURCE_DATE_EPOCH", &conversion.epoch.to_string()),
            ("TMPDIR", &to_guest(folder)),
        ] {
            environment.retain(|(known, _)| known != name);
            environment.push((name.to_owned(), value.to_owned()));
        }
        let files = Files::new(&conversion.root, &conversion.images, self.installed.clone());
        let (status, Host { files, said, .. }) = run_once(
            &self.engine,
            &self.linked,
            files,
            arguments.map(str::to_owned).to_vec(),
            environment,
            conversion.epoch,
            Some(Programs::new(
                Allowed::Ghostscript,
                &conversion.directory,
                conversion.epoch,
                stop,
            )),
            stop,
        )?;
        let said = said.unwrap_or_default();
        let complete = !said
            .windows(FIGURE_FAILED.len())
            .any(|text| text == FIGURE_FAILED);
        let target = conversion.directory.join(&pdf);
        let Some(output) = files
            .output(&to_guest(&target))
            .filter(|_| status == 0 && complete)
        else {
            return Ok(false);
        };
        let storing = stop.storing.lock();
        stop.check().map_err(anyhow::Error::msg)?;
        output.store(&target)?;
        drop(storing);
        if let Err(error) = lent.give_back() {
            tracing::warn!("converted figures are not kept: {error}");
        }
        Ok(true)
    }
}
