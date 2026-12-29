//! A TeX-compatible typesetting core.
//!
//! The engine executes TeX documents with the semantics of "TeX: The Program"
//! (Knuth) and adds the e-TeX and pdfTeX primitives that LaTeX needs. Its
//! structure and names follow that book, so comments such as `// 366` refer to
//! its sections. In contrast to the original
//!
//! - all state lives in [`Engine`], and [`paged::Paged`] tables make snapshots
//!   cheap, so a changed document can resume at a page boundary;
//! - every token and node can carry the source position it came from;
//! - files come from a [`host::Host`], so the engine runs in a browser as well.
//!
//! Parts of this crate are a port of `tex.web`, which Donald Knuth allows to be
//! used in programs that are not called TeX. The e-TeX and pdfTeX features are
//! independent implementations of the behaviour in their manuals.

mod bibliography;
pub mod charcodes;
pub mod chunked;
pub mod constants;
pub mod extcodes;
pub mod host;
mod indexes;
pub mod md5;
pub mod messages;
pub mod origin;
pub mod paged;
pub mod random;
pub mod state;

mod engine;
#[cfg(feature = "luatex")]
mod luatex;
mod nodes;
mod params;
pub mod pdf;
mod pdfconv;
mod pdfext;
mod pdfship;
pub mod pdfstate;
mod posix_regex;
pub mod snapshot;
pub mod texmf;

mod align;
mod arith;
mod cond;
mod control;
mod display;
mod dump;
pub mod encoding;
mod eqtb;
mod error;
mod etex;
pub mod etexnodes;
mod etokens;
mod etrace;
mod expand;
mod expressions;
mod ext;
mod files;
mod fonts;
mod getnext;
mod hash;
pub mod hyph;
mod init;
mod inputstack;
pub mod linebreak;
pub mod lines;
mod lists;
mod mathbuild;
mod mathlist;
mod mathsub;
mod memory;
mod micro;
pub mod microline;
#[cfg(feature = "opentype")]
mod nativefont;
#[cfg(feature = "opentype")]
mod nativemath;
#[cfg(feature = "opentype")]
mod nativeword;
mod nest;
mod pack;
mod page;
mod prefixed;
mod primitives;
mod print;
mod scan;
pub mod session;
pub mod ship;
pub mod sourcemap;
pub mod special;
mod strings;
mod tail;
mod tailfont;
pub mod texxet;
mod toklist;
mod tokshow;
mod vsplit;
pub mod xetexcodes;

pub use host::{FileKind, Host, HostFile};
pub use state::{Config, Engine, Halt, Program};
