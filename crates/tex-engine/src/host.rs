//! What the engine asks of its surroundings: file contents and nothing else.

use std::sync::Arc;

use crate::encoding::InputEncoding;

/// Which search path a file name belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    /// `\input`, `\openin` and friends.
    Tex,
    Tfm,
    VirtualFont,
    Format,
    FontMap,
    Encoding,
    Type1,
    TrueType,
    /// `NAME.RESOLUTIONpk`: a font for a printer with `\pdfpkresolution`. The host may
    /// make it.
    Bitmap,
    Image,
    /// A bibliography style.
    Bst,
    /// A database of references.
    Bib,
    /// A style for an index or glossary.
    IndexStyle,
}

/// A file delivered by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFile {
    /// The resolved name, for messages and for source positions.
    pub path: Arc<str>,
    pub data: Arc<[u8]>,
}

pub trait Host {
    /// Finds and reads a file. The name is what the document wrote, with the
    /// default extension added by TeX's own rules.
    fn read(&mut self, name: &str, kind: FileKind) -> Option<HostFile>;

    /// Resolves a family, full or PostScript name against the host's font index.
    /// The index is fixed for the session. The engine still reads the selected
    /// file through `read` with `FileKind::TrueType` to track dependencies.
    #[cfg(feature = "opentype")]
    fn find_font(
        &mut self,
        _place: &tex_opentype::FontPlace,
        _size: i32,
    ) -> Option<tex_opentype::FoundFont> {
        None
    }

    /// Modification time as seconds since 1970, for `\pdffilemoddate`.
    fn modified(&mut self, _name: &str) -> Option<i64> {
        None
    }

    /// Optional monotonic time since the start of this job in 1/65536 seconds.
    /// A host that provides it should do so consistently. Otherwise the engine
    /// uses its reproducible logical clock for `\pdfelapsedtime`.
    fn elapsed_ticks(&mut self) -> Option<u64> {
        None
    }

    /// Lets the host stop a long run. Called between commands of the main loop.
    fn cancelled(&mut self) -> bool {
        false
    }
}

/// Holds the host. Clones of the engine (snapshots) do not carry it.
#[derive(Default)]
pub struct HostSlot(pub Option<Box<dyn Host + Send>>);

impl Clone for HostSlot {
    fn clone(&self) -> Self {
        HostSlot(None)
    }
}

/// A file that is being read line by line.
#[derive(Debug, Clone)]
pub struct InFile {
    pub path: Arc<str>,
    pub data: Arc<[u8]>,
    pub pos: usize,
    /// Origin of the first byte, 0 when the position is not tracked.
    pub org_base: u32,
    /// Index in `Engine::reads`, `None` for a file that this job wrote.
    pub record: Option<usize>,
    /// `\everyeof` has been inserted.
    pub eof_seen: bool,
    /// How the bytes stand for characters, in the profile with Unicode characters.
    pub encoding: InputEncoding,
    /// Origins of the bytes in the buffer, if they are not those of the file.
    pub converted: Option<ConvertedOrigins>,
    /// The data is not from a file but from `\scantokens`.
    pub scanned: Option<ScannedText>,
}

/// The current line of a file was not in the form of the input buffer.
#[derive(Debug, Clone)]
pub struct ConvertedOrigins {
    pub origins: Arc<[u32]>,
    /// Index of the first character of the line in the buffer.
    pub line_start: usize,
}

/// What a text of `\scantokens` needs besides its characters.
#[derive(Debug, Clone)]
pub struct ScannedText {
    /// Origin of every character.
    pub origins: Arc<[u32]>,
    /// The character that ends the lines; empty if there is none.
    pub newline: Vec<u8>,
    /// Where the current line begins.
    pub line_start: usize,
    /// The parentheses of `\tracingscantokens` were printed.
    pub traced: bool,
}

/// A file opened by `\openout`.
#[derive(Debug, Clone)]
pub struct OutFile {
    pub name: String,
    pub data: Vec<u8>,
}

/// TeX Live finds project files through the path entry `.`.
pub(crate) fn plain_name(name: &str) -> &str {
    name.strip_prefix("./").unwrap_or(name)
}

/// What happened to a file of this job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnFileUse {
    pub name: String,
    /// `\openout` has emptied it; otherwise its contents were read.
    pub emptied: bool,
}

/// One request to the host. Missing files are recorded as well: creating the
/// file later must invalidate the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRecord {
    pub name: String,
    pub kind: FileKind,
    /// The contents, or `None` when the file was not found.
    pub data: Option<Arc<[u8]>>,
    /// Bytes that had an influence on the job; `usize::MAX` if its end had one.
    pub consumed: usize,
}

impl ReadRecord {
    /// True if a job that got `now` instead would have done the same so far.
    pub fn is_still_valid(&self, now: Option<&Arc<[u8]>>) -> bool {
        match (&self.data, now) {
            (None, None) => true,
            (Some(old), Some(new)) => {
                Arc::ptr_eq(old, new)
                    || match old.get(..self.consumed) {
                        Some(seen) => new.starts_with(seen),
                        None => old == new,
                    }
            }
            _ => false,
        }
    }
}
