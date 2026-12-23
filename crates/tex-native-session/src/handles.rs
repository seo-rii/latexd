//! Engines that run, and those that wait at a checkpoint.

use std::{io, sync::mpsc::Sender};
#[cfg(unix)]
use std::{
    io::{Read, Write},
    net::Shutdown,
    time::Duration,
};

use camino::Utf8PathBuf;

#[cfg(unix)]
use crate::platform::{self, Stream};
#[cfg(portable_checkpoints)]
use crate::portable;
use crate::session::{Event, Mark};

/// A draft ends the document at a checkpoint and stores only that document.
#[derive(Debug, Clone)]
pub struct Draft {
    pub ending: &'static str,
    /// The document relative to the project root.
    pub output: Utf8PathBuf,
    pub target: Utf8PathBuf,
}

/// An engine that waits at a checkpoint. It can continue any number of times.
pub enum Frozen {
    /// Ends when the connection is closed.
    #[cfg(unix)]
    Process { pid: i32, stream: Stream },
    #[cfg(portable_checkpoints)]
    Memory(std::sync::Arc<portable::Checkpoint>),
    /// It had to make room.
    #[cfg(portable_checkpoints)]
    Gone,
}

impl Frozen {
    /// Whether the document can be ended here.
    pub fn can_end(&self) -> bool {
        match self {
            #[cfg(unix)]
            Self::Process { .. } => true,
            #[cfg(portable_checkpoints)]
            Self::Memory(checkpoint) => checkpoint.finished,
            #[cfg(portable_checkpoints)]
            Self::Gone => false,
        }
    }

    /// Continues from here. A process tells later that it runs.
    pub fn resume(
        &mut self,
        run: u64,
        mark: Option<&Mark>,
        draft: Option<Draft>,
        events: &Sender<Event>,
    ) -> io::Result<Option<Running>> {
        match self {
            #[cfg(unix)]
            Self::Process { stream, .. } => {
                let _ = events;
                resume_process(stream, run, mark, draft.as_ref()).map(|()| None)
            }
            #[cfg(portable_checkpoints)]
            Self::Memory(checkpoint) => checkpoint
                .resume(run, mark.cloned(), draft, events)
                .map(|running| Some(Running::Thread(running))),
            #[cfg(portable_checkpoints)]
            Self::Gone => Err(io::ErrorKind::NotFound.into()),
        }
    }
}

/// An engine that runs.
pub enum Running {
    #[cfg(unix)]
    Process { pid: i32, stream: Stream },
    #[cfg(portable_checkpoints)]
    Thread(portable::Running),
}

impl Running {
    /// Its files are not written any more after this.
    pub fn stop(&self) {
        match self {
            #[cfg(unix)]
            Self::Process { pid, stream } => {
                platform::kill(*pid);
                let _ = stream.shutdown(Shutdown::Both);
            }
            #[cfg(portable_checkpoints)]
            Self::Thread(running) => running.stop(),
        }
    }
}

#[cfg(unix)]
fn resume_process(
    stream: &mut Stream,
    run: u64,
    mark: Option<&Mark>,
    draft: Option<&Draft>,
) -> io::Result<()> {
    let (offset, path) = mark.map_or((0, ""), |mark| (mark.offset, mark.path.as_str()));
    let empty = camino::Utf8Path::new("");
    let (target, output, ending) = draft.map_or((empty, empty, ""), |draft| {
        (&draft.target, &draft.output, draft.ending)
    });
    let command = format!("{run}\0{offset}\0{path}\0{target}\0{output}\0{ending}\0");
    let mut frame = (command.len() as u32).to_ne_bytes().to_vec();
    frame.extend_from_slice(command.as_bytes());
    stream.write_all(&frame)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut status = [0];
    stream.read_exact(&mut status)?;
    if status != *b"+" {
        return Err(io::Error::other("the checkpoint could not fork"));
    }
    Ok(())
}
