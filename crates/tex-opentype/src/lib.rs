//! OpenType and TrueType fonts for a TeX engine that behaves like XeTeX.
//!
//! The crate knows nothing about the engine. [`FontRequest`] reads what follows
//! `\font\name=`.

mod request;
mod sfnt;

pub use request::{FontPlace, FontRequest, Options, Renderer};
pub use sfnt::Tag;
