//! OpenType and TrueType fonts for a TeX engine that behaves like XeTeX.
//!
//! The crate knows nothing about the engine. [`FontRequest`] reads what follows
//! `\font\name=`, and [`FontIndex`] finds the file of a font by family, full or
//! PostScript name. A [`Face`] can be used by several [`Instance`]s, each
//! with its own size and options.

mod face;
mod index;
mod math;
mod queries;
mod request;
mod sfnt;
mod shape;

pub use face::{Face, FontMetrics, GlyphMetrics, Instance};
pub use index::{FontIndex, FoundFont};
pub use math::{Math, MathAssembly, MathAxis, MathConstants, MathCorner, MathPart, MathVariant};
pub use request::{FontPlace, FontRequest, Options, Renderer};
pub use sfnt::Tag;
pub use shape::{Direction, Glyph, Shaped};
