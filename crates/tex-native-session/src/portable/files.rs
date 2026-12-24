//! What an engine sees of the file system. Outputs stay in memory until it ends.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    fs, io,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use camino::{Utf8Path, Utf8PathBuf};

use crate::{
    handles::Places,
    platform::{to_guest, to_host, with_drive_of},
    session::SlowLine,
};

pub const CHUNK: usize = 64 * 1024;
/// Installed files that are kept in memory between runs.
const CACHED_BYTES: usize = 128 << 20;

/// Errors as WASI numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Error {
    BadDescriptor = 8,
    Exists = 20,
    Invalid = 28,
    Failed = 29,
    IsDirectory = 31,
    NotFound = 44,
    NotSupported = 52,
    NotDirectory = 54,
    NotSeekable = 70,
}

pub type Result<T> = std::result::Result<T, Error>;

/// The size of an installed file and its modification time in nanoseconds.
pub fn stamp(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    Some((metadata.len(), modified.as_nanos() as u64))
}

type CachedFile = ((u64, u64), Arc<Vec<u8>>);

/// Contents of installed files, which are the same in most runs.
#[derive(Default)]
pub struct InstalledFiles(Mutex<(HashMap<Utf8PathBuf, CachedFile>, usize)>);

impl InstalledFiles {
    fn read(&self, path: &Utf8Path, metadata: &fs::Metadata) -> io::Result<Arc<Vec<u8>>> {
        let stamp = stamp(metadata);
        if let Some((known, bytes)) = self.lock().0.get(path)
            && Some(*known) == stamp
        {
            return Ok(bytes.clone());
        }
        let bytes = Arc::new(fs::read(path)?);
        if let Some(stamp) = stamp {
            let (files, size) = &mut *self.lock();
            *size += bytes.len();
            if *size > CACHED_BYTES {
                files.clear();
                *size = bytes.len();
            }
            files.insert(path.to_owned(), (stamp, bytes.clone()));
        }
        Ok(bytes)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (HashMap<Utf8PathBuf, CachedFile>, usize)> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

/// A file that the engine writes. Copies share the parts that are the same.
#[derive(Debug, Clone, Default)]
pub struct Output {
    chunks: Vec<Arc<[u8]>>,
    size: usize,
}

impl Output {
    fn from_bytes(bytes: &[u8]) -> Self {
        let mut output = Self::default();
        output.write(0, bytes);
        output
    }

    fn write(&mut self, mut position: usize, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let (chunk, start) = (position / CHUNK, position % CHUNK);
            while chunk >= self.chunks.len() {
                self.chunks.push(vec![0; CHUNK].into());
            }
            let length = bytes.len().min(CHUNK - start);
            Arc::make_mut(&mut self.chunks[chunk])[start..start + length]
                .copy_from_slice(&bytes[..length]);
            position += length;
            bytes = &bytes[length..];
            self.size = self.size.max(position);
        }
    }

    fn read(&self, position: usize, target: &mut [u8]) -> usize {
        if position >= self.size {
            return 0;
        }
        let start = position % CHUNK;
        let length = target.len().min(CHUNK - start).min(self.size - position);
        target[..length].copy_from_slice(&self.chunks[position / CHUNK][start..start + length]);
        length
    }

    pub fn parts(&self) -> impl Iterator<Item = &[u8]> {
        let mut left = self.size;
        self.chunks.iter().map_while(move |chunk| {
            let length = left.min(CHUNK);
            left -= length;
            (length > 0).then(|| &chunk[..length])
        })
    }

    /// Replaces a file by renaming, so that nobody sees half of it.
    pub fn store(&self, target: &Utf8Path) -> io::Result<()> {
        let temporary = Utf8PathBuf::from(format!("{target}.latexd-{}", std::process::id()));
        let write = || {
            let mut file = fs::File::create(&temporary)?;
            for part in self.parts() {
                io::Write::write_all(&mut file, part)?;
            }
            drop(file);
            fs::rename(&temporary, target)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Prefix,
    Whole,
    Absent,
    Present,
    System,
}

#[derive(Debug, Clone)]
struct Observed {
    kind: Kind,
    /// The delivered prefix, or the size of an installed file.
    consumed: u64,
    stamp: u64,
}

#[derive(Debug, Clone)]
enum Source {
    Input(Arc<Vec<u8>>),
    /// An index into the files that the engine has written.
    Output(usize),
}

#[derive(Debug, Clone)]
struct OpenFile {
    path: Utf8PathBuf,
    source: Source,
    position: usize,
    writable: bool,
    append: bool,
    /// Handed out line by line, so that it is known how much the engine has read.
    by_line: bool,
}

#[derive(Debug, Clone)]
enum Descriptor {
    Terminal,
    Folder(Utf8PathBuf),
    File(OpenFile),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Terminal = 2,
    Folder = 3,
    Regular = 4,
}

pub struct Stat {
    pub kind: FileKind,
    pub size: u64,
    /// Nanoseconds since 1970, or `None` for a file of this run.
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct OpenOptions {
    pub create: bool,
    pub directory: bool,
    pub exclusive: bool,
    pub truncate: bool,
    pub writable: bool,
    pub append: bool,
}

/// The next line of a source file.
pub struct Line<'a> {
    pub path: &'a Utf8Path,
    pub start: usize,
    pub bytes: &'a [u8],
    before: &'a [u8],
}

impl<'a> Line<'a> {
    pub fn previous(&self) -> &'a [u8] {
        let before = self.before.strip_suffix(b"\n").unwrap_or(self.before);
        let start = before.iter().rposition(|byte| *byte == b'\n');
        &before[start.map_or(0, |end| end + 1)..]
    }
}

/// Everything that an engine knows of files. A copy belongs to each checkpoint.
#[derive(Clone)]
pub struct Files {
    root: Utf8PathBuf,
    guest_root: String,
    /// Compressed images, which are written at once.
    images: Utf8PathBuf,
    installed: Arc<InstalledFiles>,
    descriptors: Vec<Option<Descriptor>>,
    written: Vec<Output>,
    /// `None` is a file that the engine removed.
    outputs: BTreeMap<Utf8PathBuf, Option<usize>>,
    log: HashMap<Utf8PathBuf, Observed>,
    /// The first line of the project has been read.
    pub started_reading: bool,
    /// LuaTeX looks for the folders of all fonts, to make a new index of them.
    pub wants_font_index: bool,
    /// The last line that was read, by the end of it.
    last_line: Option<(Utf8PathBuf, usize, Duration)>,
    /// Lines after which the engine worked for long before it read the next one.
    slow_lines: Vec<SlowLine>,
    /// A line for a draft, and the inputs and offsets where it is added.
    added: Option<Arc<(String, Places)>>,
    /// Another program ran during this run, and may have made files.
    pub ran_program: bool,
    /// Those that may have read any file.
    commands: BTreeSet<String>,
}

/// Lines that took less are not noted.
const SLOW_LINE: Duration = Duration::from_millis(20);

impl OpenFile {
    fn add_line(&mut self, (line, places): &(String, Places)) {
        if let Some((_, offset)) = places.iter().find(|(path, _)| *path == self.path)
            && let Source::Input(bytes) = &self.source
            && (self.position..=bytes.len()).contains(offset)
        {
            let (before, after) = bytes.split_at(*offset);
            self.source = Source::Input(Arc::new([before, line.as_bytes(), after].concat()));
        }
    }
}

impl Files {
    pub fn new(root: &Utf8Path, images: &Utf8Path, installed: Arc<InstalledFiles>) -> Self {
        Self {
            root: root.to_owned(),
            guest_root: to_guest(root),
            // Paths of the engine come back in this form.
            images: to_host(&to_guest(images)),
            installed,
            descriptors: vec![
                Some(Descriptor::Terminal),
                Some(Descriptor::Terminal),
                Some(Descriptor::Terminal),
                Some(Descriptor::Folder("/".into())),
            ],
            written: Vec::new(),
            outputs: BTreeMap::new(),
            log: HashMap::new(),
            started_reading: false,
            wants_font_index: false,
            last_line: None,
            slow_lines: Vec::new(),
            added: None,
            ran_program: false,
            commands: BTreeSet::new(),
        }
    }

    /// A path relative to the project, or an absolute one of this system.
    fn normalize(&self, guest: &str) -> Utf8PathBuf {
        let mut parts = Vec::<String>::new();
        for part in guest.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                // Installed programs have written this path.
                #[cfg(windows)]
                drive if drive.as_bytes().get(1) == Some(&b':') => {
                    let path = to_guest(drive.into());
                    parts = path.split('/').skip(1).map(str::to_owned).collect();
                }
                name => parts.push(name.to_owned()),
            }
        }
        let absolute = with_drive_of(&self.guest_root, format!("/{}", parts.join("/")));
        match absolute.strip_prefix(&self.guest_root) {
            Some(rest) if rest.starts_with('/') => rest[1..].into(),
            _ => to_host(&absolute),
        }
    }

    fn on_disk(&self, path: &Utf8Path) -> Utf8PathBuf {
        if self.is_project(path) {
            self.root.join(path)
        } else {
            path.to_owned()
        }
    }

    fn is_project(&self, path: &Utf8Path) -> bool {
        // On Windows, `/` alone has no drive.
        !path.is_absolute() && !path.as_str().starts_with('/')
    }

    fn is_image(&self, path: &Utf8Path) -> bool {
        path.starts_with(&self.images)
    }

    /// Notes what the engine has learned, and never forgets a stronger observation.
    fn observe(&mut self, path: &Utf8Path, kind: Kind) {
        if let Some(entry) = self.log.get_mut(path) {
            if entry.kind == Kind::Absent && kind != Kind::Absent && self.ran_program {
                // It has made the file, and the engine cannot continue from here without it.
                if self.root.join(path).is_file() {
                    entry.kind = Kind::Whole;
                }
                return;
            }
            if entry.kind == Kind::Present || (entry.kind == Kind::Prefix && kind == Kind::Whole) {
                entry.kind = kind;
            }
            return;
        }
        let entry = Observed {
            kind,
            consumed: 0,
            stamp: 0,
        };
        self.log.insert(path.to_owned(), entry);
    }

    fn descriptor(&self, descriptor: i32) -> Result<&Descriptor> {
        usize::try_from(descriptor)
            .ok()
            .and_then(|index| self.descriptors.get(index)?.as_ref())
            .ok_or(Error::BadDescriptor)
    }

    fn file(&mut self, descriptor: i32) -> Result<&mut OpenFile> {
        let found = usize::try_from(descriptor)
            .ok()
            .and_then(|index| self.descriptors.get_mut(index)?.as_mut());
        match found {
            Some(Descriptor::File(file)) => Ok(file),
            Some(_) => Err(Error::NotSeekable),
            None => Err(Error::BadDescriptor),
        }
    }

    fn insert(&mut self, descriptor: Descriptor) -> i32 {
        let free = self.descriptors.iter().position(Option::is_none);
        let index = free.unwrap_or(self.descriptors.len());
        if index == self.descriptors.len() {
            self.descriptors.push(None);
        }
        self.descriptors[index] = Some(descriptor);
        index as i32
    }

    pub fn close(&mut self, descriptor: i32) -> Result<()> {
        self.descriptor(descriptor)?;
        self.descriptors[descriptor as usize] = None;
        Ok(())
    }

    pub fn kind(&self, descriptor: i32) -> Result<FileKind> {
        Ok(match self.descriptor(descriptor)? {
            Descriptor::Terminal => FileKind::Terminal,
            Descriptor::Folder(_) => FileKind::Folder,
            Descriptor::File(_) => FileKind::Regular,
        })
    }

    pub fn descriptor_stat(&mut self, descriptor: i32) -> Result<Stat> {
        let kind = self.kind(descriptor)?;
        let size = match self.descriptor(descriptor)? {
            Descriptor::File(file) => match &file.source {
                Source::Input(bytes) => bytes.len(),
                Source::Output(index) => self.written[*index].size,
            },
            _ => 0,
        };
        self.length_is_known(descriptor);
        Ok(Stat {
            kind,
            size: size as u64,
            modified: None,
        })
    }

    /// The engine can now observe the length, so a prefix is not enough. Whoever asks for it does not
    /// read lines, and may need all bytes at once.
    fn length_is_known(&mut self, descriptor: i32) {
        if let Ok(file) = self.file(descriptor)
            && file.by_line
        {
            file.by_line = false;
            let path = file.path.clone();
            self.observe(&path, Kind::Whole);
        }
    }

    /// Gives an open file another number.
    pub fn renumber(&mut self, from: i32, to: i32) -> Result<()> {
        let moved = self.descriptor(from)?.clone();
        self.descriptor(to)?;
        self.descriptors[from as usize] = None;
        self.descriptors[to as usize] = Some(moved);
        Ok(())
    }

    pub fn create_folder(&mut self, guest: &str) -> Result<()> {
        let path = self.normalize(guest);
        fs::create_dir(self.on_disk(&path)).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => Error::Exists,
            io::ErrorKind::NotFound => Error::NotFound,
            _ => Error::Failed,
        })
    }

    pub fn stat(&mut self, guest: &str) -> Result<Stat> {
        // luaotfload reads it for nothing else.
        self.wants_font_index |= guest.ends_with("/etc/fonts/fonts.conf");
        let path = self.normalize(guest);
        if let Some(output) = self.outputs.get(&path) {
            return output.map_or(Err(Error::NotFound), |index| {
                Ok(Stat {
                    kind: FileKind::Regular,
                    size: self.written[index].size as u64,
                    modified: None,
                })
            });
        }
        let metadata = fs::metadata(self.on_disk(&path));
        if self.is_project(&path) {
            let kind = match &metadata {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Kind::Absent,
                _ => Kind::Present,
            };
            self.observe(&path, kind);
        }
        let metadata = metadata.map_err(|_| Error::NotFound)?;
        Ok(Stat {
            kind: if metadata.is_dir() {
                FileKind::Folder
            } else {
                FileKind::Regular
            },
            size: metadata.len(),
            modified: stamp(&metadata).map(|(_, modified)| modified),
        })
    }

    pub fn open(&mut self, guest: &str, options: OpenOptions) -> Result<i32> {
        if guest == "/dev/null" {
            // Windows has no such file, and TeX makes no fonts without it.
            self.written.push(Output::default());
            return Ok(self.insert(Descriptor::File(OpenFile {
                path: guest.into(),
                source: Source::Output(self.written.len() - 1),
                position: 0,
                writable: options.writable,
                append: false,
                by_line: false,
            })));
        }
        let path = self.normalize(guest);
        let known = self.outputs.get(&path).copied();
        let on_disk = self.on_disk(&path);
        let metadata = match known {
            Some(_) => None,
            None => fs::metadata(&on_disk).ok(),
        };
        if metadata.as_ref().is_some_and(fs::Metadata::is_dir) {
            return if options.writable {
                Err(Error::IsDirectory)
            } else {
                Ok(self.insert(Descriptor::Folder(path)))
            };
        }
        let exists = known.flatten().is_some() || metadata.is_some();
        if options.directory {
            return Err(if exists {
                Error::NotDirectory
            } else {
                Error::NotFound
            });
        }
        if !exists && !options.create {
            if known.is_none() && self.is_project(&path) {
                self.observe(&path, Kind::Absent);
            }
            return Err(Error::NotFound);
        }
        if exists && options.exclusive {
            return Err(Error::Exists);
        }
        let by_line = !options.writable && self.is_project(&path) && !is_binary(&path);
        let source = match (known.flatten(), &metadata) {
            (Some(index), _) => {
                if options.writable && options.truncate {
                    self.written[index] = Output::default();
                }
                Source::Output(index)
            }
            (None, Some(metadata)) if !options.writable => {
                Source::Input(self.load(&path, &on_disk, metadata, by_line)?)
            }
            (None, metadata) => {
                let parent = on_disk.parent();
                if metadata.is_none() && !parent.is_some_and(Utf8Path::is_dir) {
                    return Err(Error::NotFound);
                }
                let output = match metadata {
                    Some(metadata) if !options.truncate => {
                        Output::from_bytes(&self.load(&path, &on_disk, metadata, false)?)
                    }
                    _ => Output::default(),
                };
                self.written.push(output);
                self.outputs
                    .insert(path.clone(), Some(self.written.len() - 1));
                Source::Output(self.written.len() - 1)
            }
        };
        let by_line = by_line && matches!(source, Source::Input(_));
        let mut file = OpenFile {
            path,
            source,
            position: 0,
            writable: options.writable,
            append: options.append,
            by_line,
        };
        if by_line && let Some(added) = &self.added {
            file.add_line(added);
        }
        Ok(self.insert(Descriptor::File(file)))
    }

    fn load(
        &mut self,
        path: &Utf8Path,
        on_disk: &Utf8Path,
        metadata: &fs::Metadata,
        by_line: bool,
    ) -> Result<Arc<Vec<u8>>> {
        let bytes = if self.is_project(path) {
            let bytes = fs::read(on_disk).map(Arc::new);
            self.observe(path, if by_line { Kind::Prefix } else { Kind::Whole });
            bytes
        } else if self.is_image(path) {
            // Those that were not used for longest are removed.
            if let Ok(file) = fs::OpenOptions::new().append(true).open(on_disk) {
                let _ = file.set_modified(SystemTime::now());
            }
            fs::read(on_disk).map(Arc::new)
        } else {
            if let Some((size, stamp)) = stamp(metadata) {
                self.log.entry(path.to_owned()).or_insert(Observed {
                    kind: Kind::System,
                    consumed: size,
                    stamp,
                });
            }
            self.installed.read(on_disk, metadata)
        };
        bytes.map_err(|_| Error::NotFound)
    }

    pub fn seek(&mut self, descriptor: i32, offset: i64, whence: i32) -> Result<u64> {
        if whence == 2 {
            self.length_is_known(descriptor);
        }
        let size = match &self.file(descriptor)?.source {
            Source::Input(bytes) => bytes.len(),
            Source::Output(index) => {
                let index = *index;
                self.written[index].size
            }
        };
        let file = self.file(descriptor)?;
        let base = match whence {
            0 => 0,
            1 => file.position,
            2 => size,
            _ => return Err(Error::Invalid),
        };
        let position = i64::try_from(base)
            .ok()
            .and_then(|base| base.checked_add(offset));
        file.position = position
            .and_then(|position| usize::try_from(position).ok())
            .ok_or(Error::Invalid)?;
        Ok(file.position as u64)
    }

    /// The line that a read of this file would deliver, if it is one of the project's sources.
    pub fn next_line(&self, descriptor: i32) -> Option<Line<'_>> {
        match self.descriptor(descriptor) {
            Ok(Descriptor::File(file)) if file.by_line => match &file.source {
                Source::Input(bytes) => Some(Line {
                    path: &file.path,
                    start: file.position,
                    bytes: line_at(bytes, file.position),
                    before: &bytes[..file.position.min(bytes.len())],
                }),
                Source::Output(_) => None,
            },
            _ => None,
        }
    }

    /// Notes that the engine has read a line of the project at this time of its run.
    pub fn time_line(&mut self, descriptor: i32, now: Duration) {
        let Ok(Descriptor::File(file)) = self.descriptor(descriptor) else {
            return;
        };
        if !file.by_line {
            return;
        }
        let line = (file.path.clone(), file.position, now);
        if let Some((path, end, start)) = self.last_line.replace(line)
            && let Some(spent) = now.checked_sub(start)
            && spent >= SLOW_LINE
        {
            self.slow_lines.push(SlowLine {
                path,
                end,
                start,
                spent,
            });
        }
    }

    pub fn read(&mut self, descriptor: i32, target: &mut [u8]) -> Result<usize> {
        let index = match self.descriptor(descriptor)? {
            // Nobody answers questions of the engine.
            Descriptor::Terminal => return Ok(0),
            Descriptor::Folder(_) => return Err(Error::IsDirectory),
            Descriptor::File(_) => descriptor as usize,
        };
        let Some(Descriptor::File(file)) = &mut self.descriptors[index] else {
            return Err(Error::BadDescriptor);
        };
        let length = match &file.source {
            Source::Output(output) => self.written[*output].read(file.position, target),
            Source::Input(bytes) => {
                let rest = if file.by_line {
                    line_at(bytes, file.position)
                } else {
                    bytes.get(file.position..).unwrap_or_default()
                };
                let length = rest.len().min(target.len());
                target[..length].copy_from_slice(&rest[..length]);
                length
            }
        };
        file.position += length;
        if file.by_line {
            self.started_reading = true;
            if let Some(entry) = self.log.get_mut(&file.path) {
                if length == 0 && !target.is_empty() {
                    entry.kind = Kind::Whole;
                }
                entry.consumed = entry.consumed.max(file.position as u64);
            }
        }
        Ok(length)
    }

    pub fn write(&mut self, descriptor: i32, bytes: &[u8]) -> Result<()> {
        let index = match self.descriptor(descriptor)? {
            Descriptor::Terminal => return Ok(()),
            Descriptor::Folder(_) => return Err(Error::BadDescriptor),
            Descriptor::File(_) => descriptor as usize,
        };
        let Some(Descriptor::File(file)) = &mut self.descriptors[index] else {
            return Err(Error::BadDescriptor);
        };
        let Source::Output(output) = file.source else {
            return Err(Error::BadDescriptor);
        };
        if !file.writable {
            return Err(Error::BadDescriptor);
        }
        let output = &mut self.written[output];
        if file.append {
            file.position = output.size;
        }
        output.write(file.position, bytes);
        file.position += bytes.len();
        Ok(())
    }

    /// Names in a folder. The engine asks for them when a file may be written in another case.
    pub fn names(&self, descriptor: i32) -> Result<Vec<String>> {
        let Descriptor::Folder(folder) = self.descriptor(descriptor)? else {
            return Err(Error::BadDescriptor);
        };
        let mut names = fs::read_dir(self.on_disk(folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !matches!(self.outputs.get(&folder.join(name)), Some(None)))
            .collect::<Vec<_>>();
        names.sort();
        Ok(names)
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let (from, to) = (self.normalize(from), self.normalize(to));
        let index = match self.outputs.get(&from) {
            Some(Some(index)) => *index,
            Some(None) => return Err(Error::NotFound),
            None => {
                let bytes = fs::read(self.on_disk(&from)).map_err(|_| Error::NotFound)?;
                self.written.push(Output::from_bytes(&bytes));
                self.written.len() - 1
            }
        };
        if self.is_image(&to) {
            self.outputs.remove(&from);
            let stored = self.written[index].store(&to);
            self.written[index] = Output::default();
            return stored.map_err(|_| Error::Failed);
        }
        self.outputs.insert(from, None);
        self.outputs.insert(to, Some(index));
        Ok(())
    }

    pub fn remove(&mut self, guest: &str) -> Result<()> {
        let path = self.normalize(guest);
        let on_disk = self.on_disk(&path);
        match self.outputs.get(&path) {
            Some(None) => return Err(Error::NotFound),
            Some(Some(_)) => {}
            None if on_disk.is_file() => {}
            None => return Err(Error::NotFound),
        }
        if self.is_image(&path) {
            self.outputs.remove(&path);
            let _ = fs::remove_file(on_disk);
        } else {
            self.outputs.insert(path, None);
        }
        Ok(())
    }

    /// Lets a copy of the engine continue with the present contents of its open inputs.
    pub fn reload(&mut self) -> io::Result<()> {
        let root = self.root.clone();
        for file in self.inputs() {
            let bytes = fs::read(root.join(&file.path))?;
            if bytes.len() < file.position {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            file.source = Source::Input(Arc::new(bytes));
        }
        Ok(())
    }

    /// Lets every open input continue with `text` and then end.
    pub fn replace_rest(&mut self, text: &str) {
        for file in self.inputs() {
            if let Source::Input(bytes) = &file.source {
                let read = &bytes[..file.position.min(bytes.len())];
                file.source = Source::Input(Arc::new([read, text.as_bytes()].concat()));
            }
        }
    }

    /// Adds `line` to the inputs that `places` names, at an offset not yet read.
    pub fn add_line(&mut self, line: &str, places: &Places) {
        let added = Arc::new((line.to_owned(), places.clone()));
        for file in self.inputs() {
            file.add_line(&added);
        }
        self.added = Some(added);
    }

    fn inputs(&mut self) -> impl Iterator<Item = &mut OpenFile> {
        self.descriptors
            .iter_mut()
            .filter_map(|descriptor| match descriptor {
                Some(Descriptor::File(file)) if file.by_line => Some(file),
                _ => None,
            })
    }

    /// Another program will run. It sees what was written, and can read what the document has looked for.
    pub fn before_program(&mut self) -> io::Result<()> {
        self.store()?;
        self.ran_program = true;
        for (path, entry) in &mut self.log {
            if entry.kind == Kind::Present && self.root.join(path).is_file() {
                entry.kind = Kind::Whole;
            }
        }
        Ok(())
    }

    /// Like [`Self::before_program`] for a command that may read any file.
    pub fn before_command(&mut self, command: &str) -> io::Result<()> {
        self.commands.insert(command.to_owned());
        self.before_program()
    }

    /// Another program will read `input` and write `output`, which nothing else has to know of.
    pub fn hand_over(&mut self, input: &str, output: &str) -> io::Result<()> {
        let (input, output) = (self.normalize(input), self.normalize(output));
        if let Some(Some(index)) = self.outputs.get(&input) {
            self.written[*index].store(&self.on_disk(&input))?;
        }
        self.outputs.remove(&output);
        Ok(())
    }

    /// Writes all outputs to the disk.
    pub fn store(&self) -> io::Result<()> {
        for (path, output) in &self.outputs {
            let target = self.on_disk(path);
            match output {
                Some(index) => self.written[*index].store(&target)?,
                None => match fs::remove_file(&target) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                },
            }
        }
        Ok(())
    }

    /// Writes only the project's file `path`, and to another place.
    pub fn store_one(&self, path: &Utf8Path, target: &Utf8Path) -> io::Result<()> {
        match self.outputs.get(path) {
            Some(Some(index)) => self.written[*index].store(target),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    pub fn output(&self, guest: &str) -> Option<&Output> {
        let index = self.outputs.get(&self.normalize(guest)).copied()??;
        Some(&self.written[index])
    }

    /// LaTeX opens one when the document begins.
    pub fn has_auxiliary_file(&self) -> bool {
        self.outputs
            .keys()
            .any(|path| path.extension() == Some("aux"))
    }

    /// The installed files that were read, with their sizes and modification times.
    pub fn installed_files(&self) -> impl Iterator<Item = (&Utf8Path, (u64, u64))> {
        self.log
            .iter()
            .filter(|(_, entry)| entry.kind == Kind::System)
            .map(|(path, entry)| (path.as_path(), (entry.consumed, entry.stamp)))
    }

    /// The slow lines in the form in which native engines report them.
    pub fn report_slow_lines(&self, report: &mut String) {
        let _ = write!(report, "{}\0", self.slow_lines.len());
        for line in &self.slow_lines {
            let (spent, start) = (line.spent.as_micros(), line.start.as_micros());
            let _ = write!(report, "{spent}:{start}:{}:{}\0", line.end, line.path);
        }
    }

    /// The outputs in the form in which native engines report them.
    pub fn report_outputs(&self, report: &mut String) {
        let _ = write!(report, "{}\0", self.outputs.len());
        for (path, output) in &self.outputs {
            let sign = if output.is_some() { '+' } else { '-' };
            let _ = write!(report, "{sign}{path}\0");
        }
    }

    /// What was read in the form in which native engines report it.
    pub fn report_log(&self, report: &mut String) {
        let _ = write!(report, "{}\0", self.log.len() + self.commands.len());
        for command in &self.commands {
            let _ = write!(report, "C0:0:$ {command}\0");
        }
        for (path, entry) in &self.log {
            let kind = match entry.kind {
                Kind::Prefix => 'P',
                Kind::Whole => 'A',
                Kind::Absent => 'N',
                Kind::Present => 'E',
                Kind::System => 'S',
            };
            let _ = write!(report, "{kind}{}:{}:{path}\0", entry.consumed, entry.stamp);
        }
    }

    /// Bytes of the outputs: all of them with shared ones split between their users, and those that
    /// nobody shares.
    pub fn memory(&self) -> (u64, u64) {
        share_of(self.written.iter().flat_map(|output| &output.chunks))
    }
}

pub fn share_of<'a>(chunks: impl Iterator<Item = &'a Arc<[u8]>>) -> (u64, u64) {
    let (mut all, mut own) = (0, 0);
    for chunk in chunks {
        let users = Arc::strong_count(chunk).max(1) as u64;
        all += chunk.len() as u64 / users;
        own += if users == 1 { chunk.len() as u64 } else { 0 };
    }
    (all, own)
}

fn line_at(bytes: &[u8], start: usize) -> &[u8] {
    let rest = bytes.get(start..).unwrap_or_default();
    let end = rest.iter().position(|byte| *byte == b'\n');
    &rest[..end.map_or(rest.len(), |end| end + 1)]
}

/// Files that an engine does not read line by line.
fn is_binary(path: &Utf8Path) -> bool {
    const EXTENSIONS: [&str; 36] = [
        "png", "jpg", "jpeg", "pdf", "eps", "ps", "mps", "jp2", "jbig2", "jb2", "pfb", "pfa",
        "ttf", "otf", "ttc", "tfm", "vf", "ofm", "ovf", "enc", "map", "pk", "gf", "tif", "tiff",
        "bmp", "svg", "gz", "xbb", "bb", "luc", "icc", "csv", "dat", "xdv", "dvi",
    ];
    path.extension().is_some_and(|extension| {
        EXTENSIONS
            .iter()
            .any(|binary| extension.eq_ignore_ascii_case(binary))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform;

    const READ: OpenOptions = OpenOptions {
        create: false,
        directory: false,
        exclusive: false,
        truncate: false,
        writable: false,
        append: false,
    };
    const WRITE: OpenOptions = OpenOptions {
        create: true,
        truncate: true,
        writable: true,
        ..READ
    };

    fn files(root: &Utf8Path) -> Files {
        Files::new(root, &root.join("images"), Arc::default())
    }

    fn project() -> (tempfile::TempDir, Utf8PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().canonicalize().unwrap()).unwrap();
        (directory, platform::plain(root))
    }

    fn read_all(files: &mut Files, descriptor: i32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut buffer = [0; 100];
        loop {
            let length = files.read(descriptor, &mut buffer).unwrap();
            if length == 0 {
                return lines;
            }
            lines.push(String::from_utf8(buffer[..length].to_vec()).unwrap());
        }
    }

    fn log(files: &Files) -> Vec<String> {
        let mut report = String::new();
        files.report_log(&mut report);
        let mut entries = report
            .split_terminator('\0')
            .skip(1)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        entries.sort();
        entries
    }

    #[test]
    fn sources_are_read_by_line_and_outputs_hide_the_disk() {
        let (_directory, root) = project();
        let guest = |name: &str| format!("{}/{name}", to_guest(&root));
        fs::write(root.join("main.tex"), "one\ntwo\nthree").unwrap();
        fs::write(root.join("main.aux"), "old").unwrap();
        let mut files = files(&root);

        assert_eq!(files.stat(&guest("none.tex")).err(), Some(Error::NotFound));
        let input = files.open(&guest("./x/../main.tex"), READ).unwrap();
        assert_eq!(files.next_line(input).unwrap().bytes, b"one\n");
        assert_eq!(files.read(input, &mut [0; 100]), Ok(4));
        assert_eq!(log(&files), ["N0:0:none.tex", "P4:0:main.tex"]);

        let mut copy = files.clone();
        assert_eq!(read_all(&mut files, input), ["two\n", "three"]);
        assert_eq!(log(&files), ["A13:0:main.tex", "N0:0:none.tex"]);

        fs::write(root.join("main.tex"), "one\nTWO\n").unwrap();
        copy.reload().unwrap();
        assert_eq!(read_all(&mut copy, input), ["TWO\n"]);

        let output = files.open(&guest("main.aux"), WRITE).unwrap();
        let before = files.clone();
        files.write(output, &[b'x'; 3 * CHUNK / 2]).unwrap();
        assert_eq!(
            files.stat(&guest("main.aux")).unwrap().size,
            3 * CHUNK as u64 / 2
        );
        assert_eq!(before.output(&guest("main.aux")).unwrap().size, 0);
        let again = files.open(&guest("main.aux"), READ).unwrap();
        assert!(files.next_line(again).is_none());
        assert_eq!(fs::read(root.join("main.aux")).unwrap(), b"old");
        files.rename(&guest("main.aux"), &guest("new.aux")).unwrap();
        assert_eq!(files.open(&guest("main.aux"), READ), Err(Error::NotFound));
        files.store().unwrap();
        assert!(!root.join("main.aux").exists());
        assert_eq!(
            fs::read(root.join("new.aux")).unwrap(),
            [b'x'; 3 * CHUNK / 2]
        );
    }

    #[test]
    fn the_null_device_exists_on_all_systems() {
        let (_folder, root) = project();
        let mut files = files(&root);
        for writable in [true, false] {
            let options = OpenOptions { writable, ..READ };
            let descriptor = files.open("/dev/null", options).unwrap();
            assert_eq!(files.write(descriptor, b"lost").is_ok(), writable);
            files.close(descriptor).unwrap();
        }
        let descriptor = files.open("/dev/null", READ).unwrap();
        assert_eq!(files.read(descriptor, &mut [0; 8]).unwrap(), 0);
        assert!(files.output("/dev/null").is_none());
        assert!(files.log.is_empty());
    }

    #[test]
    fn a_line_can_be_inserted() {
        let (_directory, root) = project();
        fs::write(root.join("main.tex"), "one\ntwo\n").unwrap();
        let mut files = files(&root);
        let input = files
            .open(&format!("{}/main.tex", to_guest(&root)), READ)
            .unwrap();
        files.read(input, &mut [0; 100]).unwrap();
        fs::write(root.join("main.tex"), "one\nTWO\nthree\n").unwrap();
        files.reload().unwrap();
        files.add_line("late\n", &vec![("main.tex".into(), 2)]);
        files.add_line(
            "new\n",
            &vec![("other.tex".into(), 0), ("main.tex".into(), 8)],
        );
        assert_eq!(read_all(&mut files, input), ["TWO\n", "new\n", "three\n"]);

        fs::write(root.join("other.tex"), "other\n").unwrap();
        let other = files
            .open(&format!("{}/other.tex", to_guest(&root)), READ)
            .unwrap();
        assert_eq!(read_all(&mut files, other), ["new\n", "other\n"]);
    }

    #[test]
    fn a_draft_continues_with_its_own_text() {
        let (_directory, root) = project();
        fs::write(root.join("main.tex"), "one\ntwo\nthree\n").unwrap();
        let mut files = files(&root);
        let input = files
            .open(&format!("{}/main.tex", to_guest(&root)), READ)
            .unwrap();
        files.read(input, &mut [0; 100]).unwrap();
        files.replace_rest("end\n");
        assert_eq!(read_all(&mut files, input), ["end\n"]);
    }
}
