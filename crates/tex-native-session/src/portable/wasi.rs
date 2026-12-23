//! The part of WASI that TeX engines use.

use wasmtime::{Caller, Linker};

use super::{
    EXIT_PROGRAM_NEEDED, Pacing, Parts, Recorder, before_line,
    files::{Error, FileKind, Files, OpenOptions, Stat},
    programs::Programs,
};

const SAID_BYTES: usize = 256 << 10;

/// How the engine ended.
#[derive(Debug)]
pub struct Exit(pub i32);

impl std::fmt::Display for Exit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "the engine ended with status {}", self.0)
    }
}

impl std::error::Error for Exit {}

pub struct Host {
    pub files: Files,
    pub pacing: Pacing,
    /// Without it there are no checkpoints.
    pub recorder: Option<Recorder>,
    pub parts: Option<Parts>,
    /// The end of what the engine has said, if somebody wants to know it.
    pub said: Option<Vec<u8>>,
    /// Without it no other programs run.
    pub programs: Option<Programs>,
    arguments: Vec<String>,
    environment: Vec<String>,
    /// Seconds since 1970 at which the run seems to start.
    epoch: u64,
}

impl Host {
    pub fn new(
        files: Files,
        arguments: Vec<String>,
        environment: Vec<(String, String)>,
        epoch: u64,
        pacing: Pacing,
        recorder: Option<Recorder>,
    ) -> Self {
        Self {
            files,
            pacing,
            recorder,
            parts: None,
            said: None,
            programs: None,
            arguments,
            environment: environment
                .into_iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect(),
            epoch,
        }
    }

    /// Seeds are taken before the first line of the project is read, and have to be the same in
    /// every run. Later the time goes on.
    fn nanoseconds(&self) -> u64 {
        let elapsed = if self.files.started_reading {
            self.pacing.now().as_nanos() as u64
        } else {
            0
        };
        self.epoch * 1_000_000_000 + elapsed
    }
}

/// The memory of the engine. Addresses come from it, so all of them are checked.
struct Bytes<'a>(&'a mut [u8]);

type Answer = Result<(), Error>;

impl Bytes<'_> {
    fn slice(&mut self, start: i32, length: usize) -> Result<&mut [u8], Error> {
        let start = start as u32 as usize;
        self.0
            .get_mut(start..start.saturating_add(length))
            .ok_or(Error::Invalid)
    }

    fn put(&mut self, address: i32, bytes: &[u8]) -> Answer {
        self.slice(address, bytes.len())?.copy_from_slice(bytes);
        Ok(())
    }

    fn put_u32(&mut self, address: i32, value: usize) -> Answer {
        self.put(address, &(value as u32).to_le_bytes())
    }

    fn put_u64(&mut self, address: i32, value: u64) -> Answer {
        self.put(address, &value.to_le_bytes())
    }

    fn u32(&mut self, address: i32) -> Result<u32, Error> {
        let bytes = self.slice(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// The C library passes paths relative to the only folder that it was given, which is the root.
    fn path(&mut self, start: i32, length: i32) -> Result<String, Error> {
        let bytes = self.slice(start, length as u32 as usize)?;
        Ok(format!("/{}", String::from_utf8_lossy(bytes)))
    }

    fn put_strings(&mut self, strings: &[String], pointers: i32, mut buffer: i32) -> Answer {
        for (index, text) in strings.iter().enumerate() {
            self.put_u32(pointers + 4 * index as i32, buffer as u32 as usize)?;
            self.put(buffer, text.as_bytes())?;
            self.put(buffer + text.len() as i32, &[0])?;
            buffer += text.len() as i32 + 1;
        }
        Ok(())
    }

    fn put_string_sizes(&mut self, strings: &[String], count: i32, size: i32) -> Answer {
        self.put_u32(count, strings.len())?;
        self.put_u32(size, strings.iter().map(|text| text.len() + 1).sum())
    }

    fn put_stat(&mut self, address: i32, stat: &Stat, now: u64) -> Answer {
        self.slice(address, 64)?.fill(0);
        self.put_u64(address, 1)?;
        self.put(address + 16, &[stat.kind as u8])?;
        self.put_u64(address + 24, 1)?;
        self.put_u64(address + 32, stat.size)?;
        for field in [40, 48, 56] {
            self.put_u64(address + field, stat.modified.unwrap_or(now))?;
        }
        Ok(())
    }

    /// Start and length of each part of a list of buffers.
    fn vectors(&mut self, vectors: i32, count: i32) -> Result<Vec<(i32, usize)>, Error> {
        (0..count)
            .map(|index| {
                let start = self.u32(vectors + 8 * index)? as i32;
                Ok((start, self.u32(vectors + 8 * index + 4)? as usize))
            })
            .collect()
    }
}

/// Answers a call of the engine with its memory at hand.
fn answer(
    caller: &mut Caller<'_, Host>,
    call: impl FnOnce(&mut Host, &mut Bytes<'_>) -> Answer,
) -> wasmtime::Result<i32> {
    let Some(parts) = caller.data().parts else {
        return Err(wasmtime::Error::msg("the engine has no memory"));
    };
    let (bytes, host) = parts.memory.data_and_store_mut(caller);
    let result = call(host, &mut Bytes(bytes));
    if host.files.wants_font_index {
        return Err(wasmtime::Error::new(Exit(EXIT_PROGRAM_NEEDED)));
    }
    Ok(match result {
        Ok(()) => 0,
        Err(error) => error as i32,
    })
}

fn read(host: &mut Host, bytes: &mut Bytes<'_>, call: [i32; 4]) -> Answer {
    let [descriptor, vectors, count, result] = call;
    let mut total = 0;
    for (start, length) in bytes.vectors(vectors, count)? {
        let source = host.files.next_line(descriptor).is_some();
        let mut filled = 0;
        while filled < length {
            let target = &mut bytes.slice(start, length)?[filled..];
            let got = host.files.read(descriptor, target)?;
            host.files.time_line(descriptor, host.pacing.now());
            filled += got;
            // A source file ends the read with its line.
            if got == 0 || source {
                break;
            }
        }
        total += filled;
        if filled < length || (source && filled > 0) {
            break;
        }
    }
    bytes.put_u32(result, total)
}

fn write(host: &mut Host, bytes: &mut Bytes<'_>, call: [i32; 4]) -> Answer {
    let [descriptor, vectors, count, result] = call;
    let mut written = 0;
    for (start, length) in bytes.vectors(vectors, count)? {
        let text = bytes.slice(start, length)?;
        host.files.write(descriptor, text)?;
        if let Some(said) = &mut host.said
            && host.files.kind(descriptor)? == FileKind::Terminal
        {
            said.extend_from_slice(text);
            said.drain(..said.len().saturating_sub(SAID_BYTES));
        }
        written += length;
    }
    bytes.put_u32(result, written)
}

fn list(host: &mut Host, bytes: &mut Bytes<'_>, call: (i32, i32, i32, i64, i32)) -> Answer {
    let (descriptor, buffer, length, cookie, result) = call;
    let length = length as u32 as usize;
    let mut entries = Vec::new();
    for (index, name) in host.files.names(descriptor)?.iter().enumerate() {
        if (index as i64) < cookie {
            continue;
        }
        if entries.len() >= length {
            break;
        }
        entries.extend_from_slice(&(index as u64 + 1).to_le_bytes());
        entries.extend_from_slice(&1u64.to_le_bytes());
        entries.extend_from_slice(&(name.len() as u32).to_le_bytes());
        entries.extend_from_slice(&[FileKind::Regular as u8, 0, 0, 0]);
        entries.extend_from_slice(name.as_bytes());
    }
    // An entry that does not fit is cut, and the engine asks again from there.
    entries.truncate(length);
    bytes.put(buffer, &entries)?;
    bytes.put_u32(result, entries.len())
}

/// The status of a command, or -1 if it is none that is run here.
fn run_program(mut engine: Caller<'_, Host>, command: i32) -> wasmtime::Result<i32> {
    let Some(parts) = engine.data().parts else {
        return Err(wasmtime::Error::msg("the engine has no memory"));
    };
    let (bytes, host) = parts.memory.data_and_store_mut(&mut engine);
    let text = bytes.get(command as u32 as usize..).unwrap_or_default();
    let end = text.iter().position(|byte| *byte == 0).unwrap_or(0);
    let Some(programs) = &mut host.programs else {
        return Ok(-1);
    };
    programs
        .run(&String::from_utf8_lossy(&text[..end]), &mut host.files)
        .map_err(|error| wasmtime::Error::msg(format!("{error:#}")))
}

pub fn define(linker: &mut Linker<Host>) -> wasmtime::Result<()> {
    const WASI: &str = "wasi_snapshot_preview1";
    type Engine<'a> = Caller<'a, Host>;
    linker.func_wrap(
        WASI,
        "args_get",
        |mut engine: Engine<'_>, pointers: i32, buffer: i32| {
            answer(&mut engine, |host, bytes| {
                bytes.put_strings(&host.arguments, pointers, buffer)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "args_sizes_get",
        |mut engine: Engine<'_>, count: i32, size: i32| {
            answer(&mut engine, |host, bytes| {
                bytes.put_string_sizes(&host.arguments, count, size)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "environ_get",
        |mut engine: Engine<'_>, pointers: i32, buffer: i32| {
            answer(&mut engine, |host, bytes| {
                bytes.put_strings(&host.environment, pointers, buffer)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "environ_sizes_get",
        |mut engine: Engine<'_>, count: i32, size: i32| {
            answer(&mut engine, |host, bytes| {
                bytes.put_string_sizes(&host.environment, count, size)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "clock_time_get",
        |mut engine: Engine<'_>, _clock: i32, _precision: i64, result: i32| {
            answer(&mut engine, |host, bytes| {
                bytes.put_u64(result, host.nanoseconds())
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_prestat_get",
        |mut engine: Engine<'_>, descriptor: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                // Only the root is given to the engine.
                if descriptor != 3 || host.files.kind(descriptor)? != FileKind::Folder {
                    return Err(Error::BadDescriptor);
                }
                bytes.put_u32(result, 0)?;
                bytes.put_u32(result + 4, 1)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_prestat_dir_name",
        |mut engine: Engine<'_>, _descriptor: i32, address: i32, _length: i32| {
            answer(&mut engine, |_, bytes| bytes.put(address, b"/"))
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_fdstat_get",
        |mut engine: Engine<'_>, descriptor: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                let kind = host.files.kind(descriptor)?;
                bytes.slice(result, 24)?.fill(0);
                bytes.put(result, &[kind as u8])?;
                bytes.put_u64(result + 8, 0x1fff_ffff)?;
                bytes.put_u64(result + 16, 0x1fff_ffff)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_fdstat_set_flags",
        |_descriptor: i32, _flags: i32| 0i32,
    )?;
    linker.func_wrap(
        WASI,
        "fd_filestat_get",
        |mut engine: Engine<'_>, descriptor: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                let stat = host.files.descriptor_stat(descriptor)?;
                bytes.put_stat(result, &stat, host.epoch * 1_000_000_000)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_close",
        |mut engine: Engine<'_>, descriptor: i32| {
            answer(&mut engine, |host, _| host.files.close(descriptor))
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_seek",
        |mut engine: Engine<'_>, descriptor: i32, offset: i64, whence: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                let position = host.files.seek(descriptor, offset, whence)?;
                bytes.put_u64(result, position)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_tell",
        |mut engine: Engine<'_>, descriptor: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                let position = host.files.seek(descriptor, 0, 1)?;
                bytes.put_u64(result, position)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_renumber",
        |mut engine: Engine<'_>, from: i32, to: i32| {
            answer(&mut engine, |host, _| host.files.renumber(from, to))
        },
    )?;
    linker.func_wrap(WASI, "fd_sync", |_descriptor: i32| 0i32)?;
    linker.func_wrap("latexd", "checkpoint", before_line)?;
    // The engine stops before it calls this, and the installed one does the run.
    linker.func_wrap("latexd", "system", run_program)?;
    linker.func_wrap(
        WASI,
        "fd_read",
        |mut engine: Engine<'_>, descriptor: i32, vectors: i32, count: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                read(host, bytes, [descriptor, vectors, count, result])
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_write",
        |mut engine: Engine<'_>, descriptor: i32, vectors: i32, count: i32, result: i32| {
            answer(&mut engine, |host, bytes| {
                write(host, bytes, [descriptor, vectors, count, result])
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_readdir",
        |mut engine: Engine<'_>,
         descriptor: i32,
         buffer: i32,
         length: i32,
         cookie: i64,
         result: i32| {
            answer(&mut engine, |host, bytes| {
                list(host, bytes, (descriptor, buffer, length, cookie, result))
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "path_create_directory",
        |mut engine: Engine<'_>, _folder: i32, start: i32, length: i32| {
            answer(&mut engine, |host, bytes| {
                host.files.create_folder(&bytes.path(start, length)?)
            })
        },
    )?;
    // The time of a file is that at which the run ends.
    linker.func_wrap(
        WASI,
        "path_filestat_set_times",
        |_folder: i32,
         _lookup: i32,
         _start: i32,
         _length: i32,
         _accessed: i64,
         _modified: i64,
         _flags: i32| 0i32,
    )?;
    linker.func_wrap(
        WASI,
        "path_link",
        |_folder: i32,
         _lookup: i32,
         _start: i32,
         _length: i32,
         _new_folder: i32,
         _new_start: i32,
         _new_length: i32| Error::NotSupported as i32,
    )?;
    linker.func_wrap(
        WASI,
        "path_symlink",
        |_start: i32, _length: i32, _folder: i32, _new_start: i32, _new_length: i32| {
            Error::NotSupported as i32
        },
    )?;
    linker.func_wrap(
        WASI,
        "poll_oneoff",
        |_events: i32, _results: i32, _count: i32, _result: i32| Error::NotSupported as i32,
    )?;
    linker.func_wrap(
        WASI,
        "path_filestat_get",
        |mut engine: Engine<'_>,
         _folder: i32,
         _flags: i32,
         start: i32,
         length: i32,
         result: i32| {
            answer(&mut engine, |host, bytes| {
                let stat = host.files.stat(&bytes.path(start, length)?)?;
                bytes.put_stat(result, &stat, host.epoch * 1_000_000_000)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "path_open",
        |mut engine: Engine<'_>,
         _folder: i32,
         _lookup: i32,
         start: i32,
         length: i32,
         flags: i32,
         rights: i64,
         _inherited: i64,
         descriptor_flags: i32,
         result: i32| {
            answer(&mut engine, |host, bytes| {
                let path = bytes.path(start, length)?;
                let options = OpenOptions {
                    create: flags & 1 != 0,
                    directory: flags & 2 != 0,
                    exclusive: flags & 4 != 0,
                    truncate: flags & 8 != 0,
                    writable: rights & 64 != 0,
                    append: descriptor_flags & 1 != 0,
                };
                let descriptor = host.files.open(&path, options)?;
                bytes.put_u32(result, descriptor as usize)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "path_readlink",
        |mut engine: Engine<'_>,
         _folder: i32,
         start: i32,
         length: i32,
         _buffer: i32,
         _size: i32,
         _result: i32| {
            answer(&mut engine, |host, bytes| {
                host.files.stat(&bytes.path(start, length)?)?;
                // It exists and is not a link.
                Err(Error::Invalid)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "path_remove_directory",
        |_folder: i32, _start: i32, _length: i32| Error::Failed as i32,
    )?;
    linker.func_wrap(
        WASI,
        "path_rename",
        |mut engine: Engine<'_>,
         _folder: i32,
         start: i32,
         length: i32,
         _new_folder: i32,
         new_start: i32,
         new_length: i32| {
            answer(&mut engine, |host, bytes| {
                let from = bytes.path(start, length)?;
                host.files
                    .rename(&from, &bytes.path(new_start, new_length)?)
            })
        },
    )?;
    linker.func_wrap(
        WASI,
        "path_unlink_file",
        |mut engine: Engine<'_>, _folder: i32, start: i32, length: i32| {
            answer(&mut engine, |host, bytes| {
                host.files.remove(&bytes.path(start, length)?)
            })
        },
    )?;
    linker.func_wrap(WASI, "proc_exit", |status: i32| -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(Exit(status)))
    })?;
    Ok(())
}
