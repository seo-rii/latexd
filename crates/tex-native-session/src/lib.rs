//! Incremental execution of unmodified, mature TeX engines.
//!
//! The engine runs with a small preloaded shim that keeps all of its I/O state
//! inside the process, which makes a forked copy of the process a complete
//! checkpoint at an exact input position. A build resumes the deepest checkpoint
//! whose recorded reads are still a prefix of the current project, so output is
//! the engine's own: the same bytes a clean run would have produced.
//!
//! - [`mirror`] owns the private directory in which the engine runs.
//! - [`session`] owns engine processes and their checkpoints.
//! - [`document`] repeats runs until auxiliary files settle and drives
//!   bibliography and index tools.

pub mod diagnostics;
pub mod document;
mod figures;
mod handles;
pub mod mirror;
mod pictures;
mod platform;
#[cfg(portable_checkpoints)]
mod portable;
pub mod session;
pub mod synctex;

pub use document::{BuildReport, DocumentBuilder, DocumentConfig, EngineKind, PassReport};
pub use mirror::{Mirror, SourceFile};
pub use session::{
    Cancel, DraftDocument, EngineCommand, EngineSession, RunError, SessionLimits,
    checkpoints_supported, local_epoch, wait_for_checkpoints,
};
pub use synctex::{SyncItem, parse_synctex};
