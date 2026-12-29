//! OpenType and TrueType fonts for a TeX engine that behaves like XeTeX.
//!
//! The crate knows nothing about the engine. [`FontRequest`] reads what follows
//! `\font\name=`, and [`FontIndex`] finds the file of a font by family, full or
//! PostScript name.

mod index;
mod request;
mod sfnt;

pub use index::{FontIndex, FoundFont};
pub use request::{FontPlace, FontRequest, Options, Renderer};
pub use sfnt::Tag;
