//! Engines that run, and those that wait at a checkpoint.

#[cfg(unix)]
use std::{
    fmt::Write as _,
    io::{Read, Write},
    net::Shutdown,
    time::Duration,
};
use std::{io, sync::mpsc::Sender};

use camino::Utf8PathBuf;

#[cfg(unix)]
use crate::platform::{self, Stream};
#[cfg(portable_checkpoints)]
use crate::portable;
use crate::session::{Event, Mark};

/// A run for a draft. It leaves the project alone and stores only its document.
#[derive(Debug, Clone)]
pub struct Draft {
    pub text: DraftText,
    /// The document relative to the project root.
    pub output: Utf8PathBuf,
    pub target: Utf8PathBuf,
    /// The transcript and where to store it, if somebody reads it.
    pub transcript: Option<(Utf8PathBuf, Utf8PathBuf)>,
}

/// What a draft reads that is not in the document.
#[derive(Debug, Clone)]
pub enum DraftText {
    /// Text that ends the document at the checkpoint.
    Ending(&'static str),
    /// A line that is read at the first of these places in the inputs. The rest of the document
    /// follows.
    Line { text: String, places: Places },
}

/// Inputs and offsets in them.
pub type Places = Vec<(Utf8PathBuf, usize)>;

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
    let mut command = format!("{run}\0{offset}\0{path}\0");
    let mut put = |field: &str| {
        command.push_str(field);
        command.push('\0');
    };
    let (mut target, mut output, mut ending, mut line) = ("", "", "", "");
    let mut list = String::new();
    let mut transcript = ("", "");
    if let Some(draft) = draft {
        (target, output) = (draft.target.as_str(), draft.output.as_str());
        match &draft.text {
            DraftText::Ending(text) => ending = text,
            DraftText::Line { text, places } => {
                line = text;
                for (path, offset) in places {
                    let _ = writeln!(list, "{offset}:{path}");
                }
            }
        }
        if let Some((output, target)) = &draft.transcript {
            transcript = (target.as_str(), output.as_str());
        }
    }
    for field in [
        target,
        output,
        ending,
        line,
        &list,
        transcript.0,
        transcript.1,
    ] {
        put(field);
    }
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
