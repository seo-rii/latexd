//! Strings of the style, counted so that a broken style cannot fill the memory.

use std::cell::Cell;
use std::ops::Deref;
use std::rc::Rc;

#[derive(Clone)]
pub struct Text(Rc<Counted>);

struct Counted {
    bytes: Vec<u8>,
    from_file: bool,
    live: Rc<Cell<usize>>,
}

impl Text {
    /// True for the same string in memory, not only an equal one.
    pub fn is_same(&self, other: &Text) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// True for fields of a database and strings in a style, unlike those that functions
    /// make.
    pub fn is_from_file(&self) -> bool {
        self.0.from_file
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
                counted.from_file = false;
                let live = counted.live.get() - before + counted.cost();
                counted.live.set(live);
                self
            }
            None => Text::new([&self, more].concat(), false, &self.0.live),
        }
    }

    fn new(bytes: Vec<u8>, from_file: bool, live: &Rc<Cell<usize>>) -> Text {
        let counted = Counted {
            bytes,
            from_file,
            live: live.clone(),
        };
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
        Text::new(bytes, false, &self.live)
    }

    pub fn text_from_file(&self, bytes: &[u8]) -> Text {
        Text::new(bytes.to_vec(), true, &self.live)
    }

    pub fn live(&self) -> usize {
        self.live.get()
    }
}
