//! Growing sequences that are cheap to clone.

use std::sync::Arc;

const CHUNK: usize = 256;

/// A sequence in shared chunks. A clone shares all chunks; a change copies only
/// the chunk that it touches.
#[derive(Debug, Clone)]
pub struct Chunked<T> {
    chunks: Vec<Arc<Vec<T>>>,
    len: usize,
}

impl<T> Default for Chunked<T> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            len: 0,
        }
    }
}

impl<T: Clone> Chunked<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends a value and returns its index.
    pub fn push(&mut self, value: T) -> usize {
        if self.len.is_multiple_of(CHUNK) {
            self.chunks.push(Arc::new(Vec::with_capacity(CHUNK)));
        }
        let last = self.chunks.last_mut().expect("a chunk was just added");
        Arc::make_mut(last).push(value);
        self.len += 1;
        self.len - 1
    }

    pub fn get(&self, index: usize) -> Option<&T> {
        self.chunks.get(index / CHUNK)?.get(index % CHUNK)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        Arc::make_mut(self.chunks.get_mut(index / CHUNK)?).get_mut(index % CHUNK)
    }

    /// Indices below both lengths at which the sequences may differ: those of chunks
    /// that they do not share.
    pub fn unshared<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = usize> + 'a {
        let chunks = self.chunks.iter().zip(&other.chunks).enumerate();
        chunks
            .filter(|(_, (a, b))| !Arc::ptr_eq(a, b))
            .flat_map(|(chunk, (a, b))| (0..a.len().min(b.len())).map(move |i| chunk * CHUNK + i))
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.chunks.iter().flat_map(|chunk| chunk.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_keep_their_contents() {
        let mut a = Chunked::default();
        for value in 0..600 {
            assert_eq!(a.push(value), value);
        }
        let b = a.clone();
        *a.get_mut(300).unwrap() = 999;
        a.push(7);
        assert_eq!((a.len(), b.len()), (601, 600));
        assert_eq!((a.get(300), b.get(300)), (Some(&999), Some(&300)));
        assert!(Arc::ptr_eq(&a.chunks[0], &b.chunks[0]));
        assert!(a.unshared(&b).eq(256..600));
        assert!(b.iter().copied().eq(0..600));
    }
}
