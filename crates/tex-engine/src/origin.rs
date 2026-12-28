//! Source positions of tokens and nodes.
//!
//! An origin is a number in one address space that covers all files opened by
//! the job: each opened file gets a range, and origin = start of range + byte
//! offset. Origin 0 means "no source position".
//!
//! When a file changes between two runs of a session, the new contents get a range
//! of their own. The table keeps what was replaced, so that origins in the pages
//! that the new run takes over still lead to the right place.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher};
use std::sync::Arc;

/// One opened file, or one version of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub path: Arc<str>,
    pub base: u32,
    pub len: u32,
    digest: u64,
    /// Number of changes of the file before this version.
    version: usize,
}

/// `old[start..end]` became `new[start..new_end]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    start: u32,
    end: u32,
    new_end: u32,
}

/// The changes that turn `old` into `new`, one after the other.
fn changes(old: &[u8], new: &[u8]) -> Vec<Change> {
    let whole = Change::between(old, new, 0);
    // Several places can change at once. If the number of lines is the same, compare
    // them one by one.
    let lines = |data: &[u8]| data.split_inclusive(|&c| c == b'\n').count();
    if lines(old) != lines(new) {
        return vec![whole];
    }
    let mut changes = Vec::new();
    let mut start = 0;
    let pairs = std::iter::zip(
        old.split_inclusive(|&c| c == b'\n'),
        new.split_inclusive(|&c| c == b'\n'),
    );
    for (one, two) in pairs {
        if one != two {
            changes.push(Change::between(one, two, start));
        }
        start += two.len();
    }
    match changes.len() {
        ..=100 => changes,
        _ => vec![whole],
    }
}

impl Change {
    /// The change between two pieces that start at `offset`.
    fn between(old: &[u8], new: &[u8], offset: usize) -> Self {
        let start = std::iter::zip(old, new).take_while(|(a, b)| a == b).count();
        let (old_rest, new_rest) = (&old[start..], &new[start..]);
        let same = std::iter::zip(old_rest.iter().rev(), new_rest.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let place = |at: usize| u32::try_from(offset + at).unwrap_or(u32::MAX);
        Self {
            start: place(start),
            end: place(old.len() - same),
            new_end: place(new.len() - same),
        }
    }

    fn apply(self, at: u32) -> u32 {
        if at < self.start {
            at
        } else if at >= self.end {
            self.new_end.saturating_add(at - self.end)
        } else {
            at.min(self.new_end)
        }
    }
}

#[derive(Debug, Clone)]
struct Latest {
    data: Arc<[u8]>,
    changes: Vec<Change>,
}

#[derive(Debug, Clone, Default)]
pub struct OriginTable {
    files: Vec<SourceFile>,
    next: u32,
    latest: BTreeMap<Arc<str>, Latest>,
}

fn digest(data: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(data);
    hasher.finish()
}

impl OriginTable {
    /// Registers an opened file and returns the origin of its first byte. A file
    /// that is opened again gets the same range unless it has changed.
    pub fn open(&mut self, path: &Arc<str>, data: &Arc<[u8]>) -> u32 {
        let version = match self.latest.get_mut(path) {
            None => {
                let latest = Latest {
                    data: data.clone(),
                    changes: Vec::new(),
                };
                self.latest.insert(path.clone(), latest);
                0
            }
            Some(latest) => {
                if !Arc::ptr_eq(&latest.data, data) && latest.data != *data {
                    latest.changes.extend(changes(&latest.data, data));
                }
                latest.data = data.clone();
                latest.changes.len()
            }
        };
        let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let digest = digest(data);
        // The last versions are at the end.
        if let Some(file) = self
            .files
            .iter()
            .rev()
            .find(|file| file.digest == digest && file.len == len && file.path == *path)
            && file.version == version
        {
            return file.base;
        }
        let base = self.next.max(1);
        match base.checked_add(len).and_then(|end| end.checked_add(2)) {
            Some(next) => {
                self.next = next;
                self.files.push(SourceFile {
                    path: path.clone(),
                    base,
                    len,
                    digest,
                    version,
                });
                base
            }
            None => 0,
        }
    }

    /// The file of an origin and the byte offset in its latest contents.
    pub fn resolve(&self, origin: u32) -> Option<(&SourceFile, u32)> {
        if origin == 0 {
            return None;
        }
        let index = self
            .files
            .partition_point(|file| file.base <= origin)
            .checked_sub(1)?;
        let file = &self.files[index];
        let offset = origin - file.base;
        if offset > file.len {
            return None;
        }
        let latest = self.latest.get(&file.path);
        let changes = latest.map_or(&[][..], |latest| &latest.changes[file.version..]);
        let offset = changes.iter().fold(offset, |at, change| change.apply(at));
        Some((file, offset))
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// True when the table should be started anew: numbers become scarce, or looking
    /// up old ones becomes slow.
    pub fn is_worn_out(&self) -> bool {
        self.next > u32::MAX / 2
            || self.files.len() > 20_000
            || self.latest.values().any(|file| file.changes.len() > 5000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_resolve_to_file_and_offset() {
        let mut table = OriginTable::default();
        let (a, b): (Arc<str>, Arc<str>) = ("a.tex".into(), "b.tex".into());
        let text: Arc<[u8]> = Arc::from(*b"0123456789");
        let base_a = table.open(&a, &text);
        let base_b = table.open(&b, &Arc::from(*b"01234"));
        assert_eq!(table.open(&a, &text), base_a);
        let (file, offset) = table.resolve(base_b + 4).unwrap();
        assert_eq!((&*file.path, offset), ("b.tex", 4));
        assert_eq!(table.resolve(base_a + 9).unwrap().1, 9);
        assert!(table.resolve(0).is_none());
    }

    #[test]
    fn origins_follow_the_changes_of_a_file() {
        let mut table = OriginTable::default();
        let path: Arc<str> = "a.tex".into();
        let open = |table: &mut OriginTable, text: &str| {
            let data: Arc<[u8]> = text.as_bytes().into();
            table.open(&path, &data)
        };
        let place = |table: &OriginTable, origin: u32| table.resolve(origin).unwrap().1;
        let first = open(&mut table, "one two three four");
        let second = open(&mut table, "one two and three four");
        let third = open(&mut table, "one two and three big four");
        assert!(first < second && second < third);
        assert_eq!(open(&mut table, "one two and three big four"), third);
        // "three" and "four" in all versions, and a replaced word.
        assert_eq!(
            [first + 8, second + 12, third + 12].map(|origin| place(&table, origin)),
            [12; 3]
        );
        assert_eq!(
            [first + 14, second + 18, third + 22].map(|origin| place(&table, origin)),
            [22; 3]
        );
        assert_eq!(open(&mut table, "one three four"), third + 28);
        // Something in text that has gone is now where its replacement is.
        assert_eq!([9, 20].map(|at| place(&table, third + at)), [9; 2]);

        let before = open(&mut table, "first\nmiddle\nlast\n");
        open(&mut table, "the first\nmiddle\nthe last\n");
        let after = [0, 6, 13].map(|at| place(&table, before + at));
        assert_eq!(after, [4, 10, 21]);
    }
}
