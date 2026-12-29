//! The container of OpenType fonts: table directories, collections and the
//! records of the name table.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

/// A four letter name of a table, feature, script, language or axis.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Tag(pub [u8; 4]);

impl Tag {
    /// The first four bytes of a text, filled up with spaces.
    pub fn from_text(text: &str) -> Self {
        let mut tag = [b' '; 4];
        for (to, from) in tag.iter_mut().zip(text.bytes()) {
            *to = from;
        }
        Self(tag)
    }

    /// The tag as the number that the primitives of XeTeX use.
    pub fn number(self) -> u32 {
        u32::from_be_bytes(self.0)
    }
}

impl From<u32> for Tag {
    fn from(number: u32) -> Self {
        Self(number.to_be_bytes())
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{}", char::from(byte))?;
        }
        Ok(())
    }
}

impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

pub(crate) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

pub(crate) fn i16_at(data: &[u8], at: usize) -> Option<i16> {
    u16_at(data, at).map(|value| value as i16)
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// The place of a table in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TableRange {
    pub offset: u32,
    pub length: u32,
}

/// Reads parts of a font file and keeps the block that it read last.
pub(crate) struct Source<R> {
    inner: R,
    start: u64,
    block: Vec<u8>,
}

const BLOCK: usize = 4096;

impl<R: Read + Seek> Source<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            start: 0,
            block: Vec::new(),
        }
    }

    /// `length` bytes at `offset`, or less at the end of the file.
    pub fn bytes(&mut self, offset: u64, length: usize) -> io::Result<&[u8]> {
        let end = offset.saturating_add(length as u64);
        if offset < self.start || end > self.start + self.block.len() as u64 {
            self.inner.seek(SeekFrom::Start(offset))?;
            self.block.clear();
            let wanted = length.max(BLOCK) as u64;
            self.inner
                .by_ref()
                .take(wanted)
                .read_to_end(&mut self.block)?;
            self.start = offset;
        }
        let from = (offset - self.start) as usize;
        let to = (from + length).min(self.block.len());
        Ok(&self.block[from..to])
    }

    pub fn u16(&mut self, offset: u64) -> io::Result<Option<u16>> {
        Ok(u16_at(self.bytes(offset, 2)?, 0))
    }

    pub fn table(&mut self, range: Option<TableRange>, most: usize) -> io::Result<Vec<u8>> {
        let Some(range) = range else {
            return Ok(Vec::new());
        };
        let length = (range.length as usize).min(most);
        Ok(self.bytes(range.offset.into(), length)?.to_vec())
    }

    /// The offsets of the table directories: one, or those of a collection.
    pub fn fonts(&mut self) -> io::Result<Vec<u32>> {
        let head = self.bytes(0, 12)?;
        match head.get(..4) {
            Some(b"ttcf") => {
                let count = u32_at(head, 8).unwrap_or(0).min(4096) as usize;
                let list = self.bytes(12, 4 * count)?;
                Ok((0..count).filter_map(|i| u32_at(list, 4 * i)).collect())
            }
            Some(b"\0\x01\0\0" | b"OTTO" | b"true") => Ok(vec![0]),
            _ => Ok(Vec::new()),
        }
    }

    pub fn directory(&mut self, offset: u32) -> io::Result<Directory> {
        let count = self.u16(u64::from(offset) + 4)?.unwrap_or(0);
        let records = self.bytes(u64::from(offset) + 12, 16 * usize::from(count))?;
        Ok(Directory::read(records))
    }
}

/// The tables of one font.
#[derive(Debug, Clone, Default)]
pub(crate) struct Directory(Vec<(Tag, TableRange)>);

impl Directory {
    fn read(records: &[u8]) -> Self {
        let tables = records.as_chunks::<16>().0.iter().map(|record| {
            let word = |at| u32_at(record, at).unwrap_or(0);
            let range = TableRange {
                offset: word(8),
                length: word(12),
            };
            (Tag::from(word(0)), range)
        });
        Self(tables.collect())
    }

    pub fn find(&self, tag: &[u8; 4]) -> Option<TableRange> {
        let table = self.0.iter().find(|(name, _)| name.0 == *tag)?;
        Some(table.1)
    }
}

/// A record of the name table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NameRecord {
    pub platform: u16,
    pub encoding: u16,
    pub language: u16,
    pub id: u16,
    pub text: String,
}

/// The records of a name table that are text in Unicode or Mac Roman.
pub(crate) fn name_records(table: &[u8]) -> Vec<NameRecord> {
    let count = usize::from(u16_at(table, 2).unwrap_or(0));
    let storage = usize::from(u16_at(table, 4).unwrap_or(0));
    let mut records = Vec::new();
    let all = table.get(6..).unwrap_or(&[]).as_chunks::<12>().0;
    for record in all.iter().take(count) {
        let field = |at: usize| u16_at(record, 2 * at).unwrap_or(0);
        let start = storage + usize::from(field(5));
        let Some(bytes) = table.get(start..start + usize::from(field(4))) else {
            continue;
        };
        let text = match (field(0), field(1)) {
            (0 | 3, _) => {
                let units = bytes.as_chunks::<2>().0.iter();
                let units = units.map(|pair| u16::from_be_bytes(*pair));
                char::decode_utf16(units)
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect()
            }
            (1, 0) => bytes.iter().map(|byte| mac_roman(*byte)).collect(),
            _ => continue,
        };
        records.push(NameRecord {
            platform: field(0),
            encoding: field(1),
            language: field(2),
            id: field(3),
            text,
        });
    }
    records
}

fn mac_roman(byte: u8) -> char {
    const HIGH: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø\
        ¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
    match byte {
        0..=127 => char::from(byte),
        _ => HIGH.chars().nth(usize::from(byte - 128)).unwrap_or(' '),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_padded() {
        assert_eq!(Tag::from_text("ab").0, *b"ab  ");
        assert_eq!(Tag::from_text("abcde").0, *b"abcd");
        assert_eq!(Tag::from(0x6c61_746e).to_string(), "latn");
        assert_eq!(Tag(*b"latn").number(), 0x6c61_746e);
    }

    #[test]
    fn mac_roman_has_256_characters() {
        let all: Vec<char> = (0..=255).map(mac_roman).collect();
        assert_eq!((all[0x41], all[0x80], all[0x8a]), ('A', 'Ä', 'ä'));
        assert_eq!((all[0xca], all[0xde], all[0xff]), ('\u{a0}', 'ﬁ', 'ˇ'));
    }

    #[test]
    fn sources_read_across_blocks() {
        let data: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        let mut source = Source::new(io::Cursor::new(&data));
        for (at, length) in [(0, 10), (4090, 20), (5000, 9000), (4999, 2), (19_990, 40)] {
            let end = (at + length).min(data.len());
            let read = source.bytes(at as u64, length).unwrap();
            assert_eq!(read, &data[at..end]);
        }
    }
}
