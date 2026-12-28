//! `tex-engine` for the browser viewer.
//!
//! One WebAssembly instance holds one [`Document`]. The document keeps the
//! snapshots of its session, so a build after an edit typesets only from the first
//! page that the edit can change. All logic is in ordinary Rust types; `exports`
//! only moves bytes through linear memory.

pub mod bibliography;
pub mod diagnostics;
pub mod document;
#[cfg(target_family = "wasm")]
mod exports;
pub mod files;
pub mod packed;

pub use document::{Document, Outside, Report, Settings};
