//! Strings of the style, counted so that a broken style cannot fill the memory.

use std::cell::Cell;
use std::ops::Deref;
use std::rc::Rc;

#[derive(Clone)]
pub struct Text(Rc<Counted>);

struct Counted {
    bytes: Box<[u8]>,
    live: Rc<Cell<usize>>,
}

impl Text {
    /// True for the same string in memory, not only an equal one.
    pub fn is_same(&self, other: &Text) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for Text {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0.bytes
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.live.set(self.live.get() - cost(&self.bytes));
    }
}

/// About what the allocator needs.
fn cost(bytes: &[u8]) -> usize {
    bytes.len() + 64
}

#[derive(Default)]
pub struct Heap {
    live: Rc<Cell<usize>>,
}

impl Heap {
    pub fn text(&self, bytes: impl Into<Box<[u8]>>) -> Text {
        let bytes = bytes.into();
        self.live.set(self.live.get() + cost(&bytes));
        Text(Rc::new(Counted {
            bytes,
            live: self.live.clone(),
        }))
    }

    pub fn live(&self) -> usize {
        self.live.get()
    }
}
