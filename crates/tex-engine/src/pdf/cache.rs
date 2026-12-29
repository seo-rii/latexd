//! What the next PDF files of a job take over from the earlier ones.
//!
//! A preview writes files for each version of a document. Most of the font
//! programs, subsets and compressed streams in them are the same as before.

use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::fontmap::FontMap;
use super::image::{Conversion, Picture};
use super::type1::{Type1Font, Type1Subset, parse_encoding_file};
use super::writer::compress;
use crate::md5::md5;

/// Rounds that an unused entry stays. A round is one call of the PDF writer.
const ROUNDS: u32 = 8;

type Encoding = Vec<Option<String>>;

/// Shared by all clones of an engine.
#[derive(Debug, Clone, Default)]
pub struct PdfCache(Arc<Mutex<Entries>>);

#[derive(Debug, Default)]
struct Entries {
    round: u32,
    fonts: Memo<String, (Arc<[u8]>, Option<Arc<Type1Font>>)>,
    encodings: Memo<String, (Arc<[u8]>, Arc<Encoding>)>,
    /// By the address of the file, which the value keeps, and by level.
    pictures: Memo<(usize, Conversion), (Arc<[u8]>, Arc<Picture>)>,
    font_map: Option<(Arc<[u8]>, FontMap)>,
    /// By the address of the font and the glyph names. The value keeps the font, so
    /// the address stays its own.
    subsets: Memo<(usize, String, BTreeSet<String>), (Arc<Type1Font>, Arc<Type1Subset>)>,
    /// By digest and length of the data, and by level.
    streams: Memo<([u8; 16], usize, u32), Arc<[u8]>>,
}

#[derive(Debug)]
struct Memo<K, V>(HashMap<K, (V, u32)>);

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Eq + Hash, V: Clone> Memo<K, V> {
    fn get(&mut self, key: &K, round: u32) -> Option<V> {
        let (value, used) = self.0.get_mut(key)?;
        *used = round;
        Some(value.clone())
    }

    fn insert(&mut self, key: K, value: V, round: u32) {
        self.0.insert(key, (value, round));
    }

    fn expire(&mut self, round: u32) {
        self.0.retain(|_, (_, used)| *used + ROUNDS > round);
    }
}

fn same(one: &Arc<[u8]>, two: &Arc<[u8]>) -> bool {
    Arc::ptr_eq(one, two) || one == two
}

impl PdfCache {
    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends a round and drops what has not been used for a while.
    pub fn end_round(&self) {
        let entries = &mut *self.entries();
        entries.round += 1;
        entries.fonts.expire(entries.round);
        entries.encodings.expire(entries.round);
        entries.pictures.expire(entries.round);
        entries.subsets.expire(entries.round);
        entries.streams.expire(entries.round);
    }

    /// The font map in `data`. It keeps the data of one map only.
    pub fn font_map(&self, data: Arc<[u8]>) -> FontMap {
        let entries = &mut *self.entries();
        if let Some((old, map)) = &entries.font_map
            && same(old, &data)
        {
            return map.clone();
        }
        let map = FontMap::new(&data);
        entries.font_map = Some((data, map.clone()));
        map
    }

    pub fn type1(&self, file: &str, data: Arc<[u8]>) -> Option<Arc<Type1Font>> {
        let entries = &mut *self.entries();
        let key = file.to_owned();
        if let Some((old, font)) = entries.fonts.get(&key, entries.round)
            && same(&old, &data)
        {
            return font;
        }
        let font = Type1Font::parse(&data).map(Arc::new);
        let value = (data, font.clone());
        entries.fonts.insert(key, value, entries.round);
        font
    }

    pub fn encoding(&self, file: &str, data: Arc<[u8]>) -> Arc<Encoding> {
        let entries = &mut *self.entries();
        let key = file.to_owned();
        if let Some((old, encoding)) = entries.encodings.get(&key, entries.round)
            && same(&old, &data)
        {
            return encoding;
        }
        let encoding = Arc::new(parse_encoding_file(&data));
        let value = (data, encoding.clone());
        entries.encodings.insert(key, value, entries.round);
        encoding
    }

    pub fn picture(&self, png: &Arc<[u8]>, conversion: Conversion) -> Result<Arc<Picture>, String> {
        let entries = &mut *self.entries();
        let key = (png.as_ptr() as usize, conversion);
        if let Some((_, picture)) = entries.pictures.get(&key, entries.round) {
            return Ok(picture);
        }
        let picture = Arc::new(Picture::from_png(png, conversion)?);
        let value = (png.clone(), picture.clone());
        entries.pictures.insert(key, value, entries.round);
        Ok(picture)
    }

    pub fn subset(
        &self,
        font: &Arc<Type1Font>,
        tag: &str,
        used: &BTreeSet<String>,
    ) -> Arc<Type1Subset> {
        let entries = &mut *self.entries();
        let key = (Arc::as_ptr(font) as usize, tag.to_owned(), used.clone());
        if let Some((_, subset)) = entries.subsets.get(&key, entries.round) {
            return subset;
        }
        let subset = Arc::new(font.subset(tag, used));
        let value = (font.clone(), subset.clone());
        entries.subsets.insert(key, value, entries.round);
        subset
    }

    pub fn compressed(&self, data: &[u8], level: u32) -> Arc<[u8]> {
        let entries = &mut *self.entries();
        let key = (md5(data), data.len(), level);
        if let Some(stream) = entries.streams.get(&key, entries.round) {
            return stream;
        }
        let stream: Arc<[u8]> = compress(data, level).into();
        entries.streams.insert(key, stream.clone(), entries.round);
        stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_streams_are_dropped() {
        let cache = PdfCache::default();
        let first = cache.compressed(b"some words", 9);
        for _ in 0..3 * ROUNDS {
            cache.compressed(b"other words", 9);
            assert!(Arc::ptr_eq(
                &cache.compressed(b"other words", 9),
                &cache.clone().compressed(b"other words", 9)
            ));
            cache.end_round();
        }
        assert_eq!(cache.entries().streams.0.len(), 1);
        let again = cache.compressed(b"some words", 9);
        assert!(!Arc::ptr_eq(&first, &again));
        assert_eq!(first, again);
    }

    #[test]
    fn a_changed_file_is_read_again() {
        let cache = PdfCache::default();
        let [one, two] = [&b"/E [/a] def"[..], b"/E [/b] def"].map(Arc::<[u8]>::from);
        let name = |encoding: Arc<Encoding>| encoding[0].clone();
        assert_eq!(
            name(cache.encoding("e.enc", one.clone())).as_deref(),
            Some("a")
        );
        assert_eq!(name(cache.encoding("e.enc", two)).as_deref(), Some("b"));
        assert_eq!(name(cache.encoding("e.enc", one)).as_deref(), Some("a"));

        let lookup = |line: &[u8]| cache.font_map(line.into()).lookup("a").unwrap().font_file;
        assert_eq!(lookup(b"a A <a.pfb").as_deref(), Some("a.pfb"));
        assert_eq!(lookup(b"a A <b.pfb").as_deref(), Some("b.pfb"));
    }
}
