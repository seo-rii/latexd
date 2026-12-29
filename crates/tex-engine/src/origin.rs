//! Source positions of tokens and nodes.
//!
//! An origin is a number in one address space that covers all files opened by
//! the job: each opened file gets a range, and origin = start of range + byte
//! offset. Origin 0 means "no source position".
//!
//! When a file changes between two runs of a session, the new contents get a range
//! of their own. The table keeps what was replaced, so that origins in the pages
//! that the new run takes over still lead to the right place.

use std::collections::{BTreeMap, HashMap};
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

/// The changes that turn `old` into `new`, one after the other. Several places can
/// change at once.
fn changes(old: &[u8], new: &[u8]) -> Vec<Change> {
    let whole = Change::between(old, new, 0);
    let old: Vec<&[u8]> = old.split_inclusive(|&c| c == b'\n').collect();
    let new: Vec<&[u8]> = new.split_inclusive(|&c| c == b'\n').collect();
    let mut changes = Vec::new();
    let (mut i, mut j, mut start) = (0, 0, 0);
    let anchors = same_lines(&old, &new);
    for (next_i, next_j) in anchors.into_iter().chain([(old.len(), new.len())]) {
        let (one, two) = (&old[i..next_i], &new[j..next_j]);
        if one.len() == two.len() {
            for (one, two) in std::iter::zip(one, two) {
                if one != two {
                    changes.push(Change::between(one, two, start));
                }
                start += two.len();
            }
        } else {
            let (one, two) = (one.concat(), two.concat());
            changes.push(Change::between(&one, &two, start));
            start += two.len();
        }
        (i, j) = (next_i, next_j);
    }
    match changes.len() {
        ..=100 => changes,
        _ => vec![whole],
    }
}

/// Lines that are the same in both texts, in ascending order: all at the start and at
/// the end, and those between that occur only once.
fn same_lines(old: &[&[u8]], new: &[&[u8]]) -> Vec<(usize, usize)> {
    let start = std::iter::zip(old, new).take_while(|(a, b)| a == b).count();
    let end = std::iter::zip(old[start..].iter().rev(), new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (old.len() - end, new.len() - end);
    let old_places = single_lines(&old[start..old_end]);
    let new_places = single_lines(&new[start..new_end]);
    let mut pairs: Vec<(usize, usize)> = old_places
        .iter()
        .filter_map(|(line, place)| Some((*place, *new_places.get(line)?)))
        .map(|(old, new)| (start + old, start + new))
        .collect();
    pairs.sort_unstable();
    (0..start)
        .map(|index| (index, index))
        .chain(longest_ascending(&pairs))
        .chain((0..end).map(|index| (old_end + index, new_end + index)))
        .collect()
}

/// Where the lines are that occur once.
fn single_lines<'a>(lines: &[&'a [u8]]) -> HashMap<&'a [u8], usize> {
    let mut places: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        places.entry(line).or_default().push(index);
    }
    let single = places.into_iter().filter(|(_, places)| places.len() == 1);
    single.map(|(line, places)| (line, places[0])).collect()
}

/// As many of the pairs as possible, so that the second numbers ascend as well.
fn longest_ascending(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // The last pairs of the best sequences of each length, and what comes before.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::new();
    for (index, pair) in pairs.iter().enumerate() {
        let length = ends.partition_point(|&end| pairs[end].1 < pair.1);
        before.push(length.checked_sub(1).map(|last| ends[last]));
        match ends.get_mut(length) {
            Some(end) => *end = index,
            None => ends.push(index),
        }
    }
    let mut sequence: Vec<_> = std::iter::successors(ends.last().copied(), |&index| before[index])
        .map(|index| pairs[index])
        .collect();
    sequence.reverse();
    sequence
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
    /// End of one scalar, in the latest version of a UTF-8 source. A token
    /// created by a macro may point to the command, so use the input bytes.
    #[cfg(feature = "opentype")]
    pub(crate) fn character_end(&self, path: &Arc<str>, at: u32) -> u32 {
        let Some(data) = self
            .latest
            .get(path)
            .and_then(|f| f.data.get(at as usize..))
        else {
            return at.saturating_add(1);
        };
        let n = match data.first() {
            Some(0xc2..=0xdf) => 2,
            Some(0xe0..=0xef) => 3,
            Some(0xf0..=0xf4) => 4,
            _ => 1,
        };
        if data
            .get(..n)
            .is_some_and(|bytes| std::str::from_utf8(bytes).is_ok())
        {
            at.saturating_add(n as u32)
        } else {
            at.saturating_add(1)
        }
    }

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

    #[test]
    fn origins_follow_lines_that_move() {
        let mut table = OriginTable::default();
        let path: Arc<str> = "a.tex".into();
        let old = "one\n\ntwo\nthree\n\nfour\nfive\nsix\n";
        let new = "the one\n\ntwo\nthree and\nor\n\nfour\nsix\nfive\nsix\nsix\n";
        let before = table.open(&path, &Arc::from(old.as_bytes()));
        table.open(&path, &Arc::from(new.as_bytes()));
        for word in ["one", "two", "three", "four", "five", "six"] {
            let at = u32::try_from(old.find(word).unwrap()).unwrap();
            let (_, place) = table.resolve(before + at).unwrap();
            assert!(new[place as usize..].starts_with(word), "{word} at {place}");
        }
    }
}
