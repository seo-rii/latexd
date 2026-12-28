//! Source positions of tokens and nodes.
//!
//! An origin is a number in one address space that covers all files opened by
//! the job: each opened file gets a range, and origin = start of range + byte
//! offset. Origin 0 means "no source position".

use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub path: Arc<str>,
    pub base: u32,
    pub len: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OriginTable {
    files: Vec<SourceFile>,
    next: u32,
}

impl OriginTable {
    /// Registers an opened file and returns the origin of its first byte. A file
    /// that is opened again gets the same range.
    pub fn open(&mut self, path: &Arc<str>, len: usize) -> u32 {
        let len = u32::try_from(len).unwrap_or(u32::MAX);
        if let Some(file) = self
            .files
            .iter()
            .find(|file| file.path == *path && file.len == len)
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
                });
                base
            }
            None => 0,
        }
    }

    /// The file and byte offset of an origin.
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
        (offset <= file.len).then_some((file, offset))
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_resolve_to_file_and_offset() {
        let mut table = OriginTable::default();
        let (a, b): (Arc<str>, Arc<str>) = ("a.tex".into(), "b.tex".into());
        let base_a = table.open(&a, 10);
        let base_b = table.open(&b, 5);
        assert_eq!(table.open(&a, 10), base_a);
        let (file, offset) = table.resolve(base_b + 4).unwrap();
        assert_eq!((&*file.path, offset), ("b.tex", 4));
        assert_eq!(table.resolve(base_a + 9).unwrap().1, 9);
        assert!(table.resolve(0).is_none());
    }
}
