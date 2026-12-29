//! The container of OpenType fonts.

use std::fmt;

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
}
