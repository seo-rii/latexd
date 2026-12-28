//! Requests to the caller.

use std::sync::Arc;

use crate::{FileKind, Read, ReadRecord};

pub struct Files<'a, 'b> {
    read: &'a mut Read<'b>,
    pub reads: Vec<ReadRecord>,
}

impl<'a, 'b> Files<'a, 'b> {
    pub fn new(read: &'a mut Read<'b>) -> Self {
        Self {
            read,
            reads: Vec::new(),
        }
    }

    /// Names are bytes in BibTeX. Those that are not UTF-8 cannot be found here.
    pub fn read(&mut self, name: &[u8], kind: FileKind) -> Option<Arc<[u8]>> {
        let name = String::from_utf8_lossy(name).into_owned();
        let data = (self.read)(&name, kind);
        self.reads.push(ReadRecord {
            name,
            kind,
            data: data.clone(),
        });
        data
    }
}
