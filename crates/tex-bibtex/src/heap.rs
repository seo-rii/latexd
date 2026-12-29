//! Strings of the style, counted so that a broken style cannot fill the memory.

use std::cell::Cell;
use std::ops::Deref;
use std::rc::Rc;

#[derive(Clone)]
pub struct Text(Rc<Counted>);

struct Counted {
    bytes: Vec<u8>,
    live: Rc<Cell<usize>>,
}

impl Text {
    /// True for the same string in memory, not only an equal one.
    pub fn is_same(&self, other: &Text) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn is_shared(&self) -> bool {
        Rc::strong_count(&self.0) > 1
    }

    /// Adds `more` at the end. This does not copy a text that nothing else uses: styles
    /// make long lists piece by piece.
    pub fn joined(mut self, more: &[u8]) -> Text {
        match Rc::get_mut(&mut self.0) {
            Some(counted) => {
                let before = counted.cost();
                counted.bytes.extend_from_slice(more);
                let live = counted.live.get() - before + counted.cost();
                counted.live.set(live);
                self
            }
            None => Text::new([&self, more].concat(), &self.0.live),
        }
    }

    fn new(bytes: Vec<u8>, live: &Rc<Cell<usize>>) -> Text {
        let live = live.clone();
        let counted = Counted { bytes, live };
        counted.live.set(counted.live.get() + counted.cost());
        Text(Rc::new(counted))
    }
}

impl Deref for Text {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0.bytes
    }
}

impl Counted {
    /// About what the allocator needs.
    fn cost(&self) -> usize {
        self.bytes.capacity() + 64
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.live.set(self.live.get() - self.cost());
    }
}

#[derive(Default)]
pub struct Heap {
    live: Rc<Cell<usize>>,
}

impl Heap {
    pub fn text(&self, bytes: impl Into<Vec<u8>>) -> Text {
        let mut bytes = bytes.into();
        bytes.shrink_to_fit();
        Text::new(bytes, &self.live)
    }

    pub fn live(&self) -> usize {
        self.live.get()
    }
}
