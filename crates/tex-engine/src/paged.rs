//! Flat arrays with page-level change tracking.
//!
//! The engine keeps its large tables (node memory, equivalents, hash table,
//! string pool, font data) in `Paged` vectors. A snapshot copies only the pages
//! that changed since the previous snapshot and shares all the others.

use std::sync::Arc;

pub const PAGE_BITS: usize = 9;
pub const PAGE_LEN: usize = 1 << PAGE_BITS;

/// A flat vector that knows which pages were written since the last snapshot.
#[derive(Clone)]
pub struct Paged<T> {
    v: Vec<T>,
    dirty: Vec<bool>,
    /// The page images of the most recent snapshot or restore. `None` marks a
    /// page that still holds the default value everywhere.
    base: Vec<Option<Arc<[T]>>>,
    default: T,
}

/// A shareable image of a [`Paged`] vector.
#[derive(Clone)]
pub struct PagedImage<T> {
    pages: Vec<Option<Arc<[T]>>>,
    len: usize,
    default: T,
}

impl<T: Copy + PartialEq> Paged<T> {
    pub fn new(default: T, len: usize) -> Self {
        let pages = len.div_ceil(PAGE_LEN);
        Self {
            v: vec![default; len],
            dirty: vec![false; pages],
            base: vec![None; pages],
            default,
        }
    }

    pub fn len(&self) -> usize {
        self.v.len()
    }

    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    #[inline(always)]
    pub fn get(&self, i: i32) -> T {
        self.v[i as u32 as usize]
    }

    #[inline(always)]
    pub fn set(&mut self, i: i32, value: T) {
        let i = i as u32 as usize;
        self.v[i] = value;
        self.dirty[i >> PAGE_BITS] = true;
    }

    /// Makes index `i` valid.
    pub fn ensure(&mut self, i: i32) {
        let need = i as u32 as usize + 1;
        if need > self.v.len() {
            let len = need.max(self.v.len() + self.v.len() / 2).max(PAGE_LEN);
            self.resize(len);
        }
    }

    fn resize(&mut self, len: usize) {
        // The image of a partly used page has the old length, so take it again.
        let partial = self.v.len().min(len);
        self.v.resize(len, self.default);
        let pages = len.div_ceil(PAGE_LEN);
        self.dirty.resize(pages, false);
        self.base.resize(pages, None);
        if !partial.is_multiple_of(PAGE_LEN) {
            self.dirty[partial >> PAGE_BITS] = true;
        }
    }

    pub fn as_slice(&self) -> &[T] {
        &self.v
    }

    fn page_range(&self, page: usize) -> std::ops::Range<usize> {
        let start = page << PAGE_BITS;
        start..(start + PAGE_LEN).min(self.v.len())
    }

    /// Captures the current contents. Costs one copy per changed page.
    pub fn snapshot(&mut self) -> PagedImage<T> {
        for page in 0..self.dirty.len() {
            if self.dirty[page] {
                let range = self.page_range(page);
                self.base[page] = Some(Arc::from(&self.v[range]));
                self.dirty[page] = false;
            }
        }
        PagedImage {
            pages: self.base.clone(),
            len: self.v.len(),
            default: self.default,
        }
    }

    /// Brings the vector back to `image`. Pages shared with the current state
    /// are not copied.
    pub fn restore(&mut self, image: &PagedImage<T>) {
        if self.v.len() != image.len {
            self.resize(image.len);
        }
        for page in 0..self.dirty.len() {
            let same = !self.dirty[page]
                && match (&self.base[page], &image.pages[page]) {
                    (None, None) => true,
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                };
            if same {
                continue;
            }
            let range = self.page_range(page);
            match &image.pages[page] {
                Some(data) => self.v[range].copy_from_slice(data),
                None => self.v[range].fill(self.default),
            }
            self.base[page] = image.pages[page].clone();
            self.dirty[page] = false;
        }
    }

    /// Number of pages written since the last snapshot or restore.
    pub fn dirty_pages(&self) -> usize {
        self.dirty.iter().filter(|dirty| **dirty).count()
    }
}

impl<T: Copy + PartialEq> PagedImage<T> {
    /// The value at `i`; the default outside of the table.
    #[inline]
    pub fn get(&self, i: i32) -> T {
        let i = i as u32 as usize;
        match self.pages.get(i >> PAGE_BITS) {
            Some(Some(page)) => page.get(i % PAGE_LEN).copied().unwrap_or(self.default),
            _ => self.default,
        }
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// True if both images share this page, which needs no look at its contents.
    pub fn shares_page(&self, other: &Self, page: usize) -> bool {
        match (self.pages.get(page), other.pages.get(page)) {
            (Some(Some(a)), Some(Some(b))) => Arc::ptr_eq(a, b),
            (None | Some(None), None | Some(None)) => true,
            _ => false,
        }
    }

    /// The first index below `end` at which the images differ, or `end`.
    pub fn first_difference(&self, other: &Self, end: i32) -> i32 {
        let end = end.max(0);
        for page in 0..(end as usize).div_ceil(PAGE_LEN) {
            if !self.shares_page(other, page) {
                let start = (page * PAGE_LEN) as i32;
                let stop = end.min(start + PAGE_LEN as i32);
                if let Some(i) = (start..stop).find(|&i| self.get(i) != other.get(i)) {
                    return i;
                }
            }
        }
        end
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of pages that are not shared with `other`.
    pub fn pages_not_shared_with(&self, other: &Self) -> usize {
        self.pages
            .iter()
            .enumerate()
            .filter(|(i, page)| match (page, other.pages.get(*i)) {
                (None, Some(None)) => false,
                (Some(a), Some(Some(b))) => !Arc::ptr_eq(a, b),
                _ => true,
            })
            .count()
    }
}

/// An empty stand-in, used while the owner is cloned without its tables.
impl<T: Copy + Default> Default for Paged<T> {
    fn default() -> Self {
        Self {
            v: Vec::new(),
            dirty: Vec::new(),
            base: Vec::new(),
            default: T::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_copies_only_changed_pages() {
        let mut table = Paged::new(0i32, PAGE_LEN * 8);
        table.set(3, 7);
        let first = table.snapshot();
        table.set((PAGE_LEN * 5 + 1) as i32, 9);
        let second = table.snapshot();
        assert_eq!(second.pages_not_shared_with(&first), 1);
        let place = (PAGE_LEN * 5 + 1) as i32;
        assert_eq!((second.get(place), first.get(place)), (9, 0));
        assert_eq!(first.first_difference(&second, i32::MAX - 600), place);
        assert_eq!(first.first_difference(&second, place), place);
        assert_eq!(first.first_difference(&second, 3), 3);
        table.restore(&first);
        assert_eq!(table.get(3), 7);
        assert_eq!(table.get((PAGE_LEN * 5 + 1) as i32), 0);
        table.restore(&second);
        assert_eq!(table.get((PAGE_LEN * 5 + 1) as i32), 9);
    }

    #[test]
    fn restore_undoes_unsaved_writes_and_growth() {
        let mut table = Paged::new(1u8, 10);
        table.set(9, 4);
        let image = table.snapshot();
        table.set(2, 8);
        table.ensure(5000);
        table.set(5000, 3);
        table.set(12, 5);
        table.restore(&image);
        assert_eq!(table.len(), 10);
        assert_eq!((table.get(2), table.get(9)), (1, 4));
        table.ensure(600);
        assert_eq!((table.get(12), table.get(600)), (1, 1));
    }

    #[test]
    fn restore_after_growth_keeps_later_image() {
        let mut table = Paged::new(0u32, 100);
        let small = table.snapshot();
        table.ensure(2000);
        table.set(1999, 5);
        table.set(50, 6);
        let large = table.snapshot();
        table.restore(&small);
        table.restore(&large);
        assert_eq!((table.get(1999), table.get(50)), (5, 6));
    }
}
