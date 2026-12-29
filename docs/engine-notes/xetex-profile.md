# XeTeX profile of `tex-engine`: design

Goal: documents written for XeLaTeX (fontspec, unicode-math, polyglossia, Korean and
other scripts) are typeset by the same engine, incrementally, in the daemon and later in
the browser. The reference is the installed `xetex` 0.999995 with `xdvipdfmx`.

## Rules for the source of knowledge

- Behaviour comes from "TeX: The Program", the e-TeX manual, "The XeTeX reference guide",
  the OpenType specification, the dvipdfmx user's guide, `.sty`/`.def` files and black-box
  runs of the installed programs. The sources of XeTeX,
  xdvipdfmx, dvipdfmx, pdfTeX and `etex.ch` are not used.
- Rust crates with MIT, Apache-2.0, BSD or Zlib licences may be used (`rustybuzz` or
  `harfrust`, `ttf-parser`, `subsetter`, `unicode-normalization`, ...). No GPL crates. No C
  libraries. Everything must build for `wasm32-wasip1`.

## Profile

`Config::program` is `Program::PdfTex` (default) or `Program::XeTex`. One binary has both.
Everything the 8-bit profile does today must stay the same to the byte: TRIP test,
`tests/programs.rs`, `scripts/compare_tex_engine.py`, format files, speed within 2 %.
Code that brings in the OpenType libraries stands behind the cargo feature `opentype` of
`tex-engine` (default on), so that the browser module for 8-bit documents can leave it out.

## Characters

- A character is a code point 0..=0x10FFFF in tokens, `cur_chr`, `\chardef` and the tables.
  A character token is `cmd * 2^21 + chr`; `CS_TOKEN_FLAG` moves above that range. The
  layout of tokens is the same in both profiles.
- The input buffer stays bytes. In the XeTeX profile `get_next` decodes UTF-8 there, so
  source positions (`origin.rs`) stay byte offsets, one position per character.
- `eqtb` keeps its regions for 0..=255 where they are. The codes of characters from 256 on
  (cat, lc, uc, sf, math, del, character class, and what `\catcode` & co. need for
  grouping and `\global`) are in a further paged region at the end that only the XeTeX
  profile has. Pages that were never written cost nothing.
- Strings are UTF-8 bytes in the pool. A one-character string of a character above 255 is
  made on demand.
- `b1` of a character node has 16 bits. Characters of TFM fonts fit. Text in OpenType
  fonts is not made of character nodes, see below.

## Text in OpenType fonts ("native" fonts)

- A native word is a whatsit node with a subtype of its own. Its contents are not in node
  memory: the node holds an index into a table of `Arc<NativeWord>` in the engine state
  (`Chunked`, like `PdfState::specs`), so that copies and snapshots share it.
  `NativeWord { font, text: Arc<str>, origins: Arc<[u32]> (one per char), glyphs: Arc<[NativeGlyph]> }`,
  `NativeGlyph { id: u16, x: i32, y: i32, cluster: u32 }` with positions in scaled points from
  the start of the word. Width, height and depth are in the node as in a box.
  A second subtype is a single glyph (`\XeTeXglyph`, OpenType math), a third a picture
  (`\XeTeXpicfile`, `\XeTeXpdffile`).
- The renderer gets logical text, glyph ids and clusters and makes no layout decision.

## Library crate `crates/tex-opentype`

It knows nothing about the engine. All lengths that it returns are scaled points
(`i32`, 16.16), rounded like XeTeX.

```rust
/// What follows `\font\x=`: `"Name/BI/OT:script=latn;+smcp;mapping=tex-text;color=FF0000"`
/// or `"[path/file.otf:0]/OT:features"`.
pub struct FontRequest { pub place: FontPlace, pub options: Options }
pub enum FontPlace { File { name: String, index: u32 }, Name { name: String, bold: bool, italic: bool, optical_size: Option<f64> } }
impl FontRequest { pub fn parse(text: &str) -> Option<Self> }

/// An index of the fonts of a machine or project, by family, full and PostScript name.
pub struct FontIndex { .. }        // built from (path, bytes) pairs; serializable
impl FontIndex { pub fn find(&self, name: &str, bold: bool, italic: bool, size: i32) -> Option<FoundFont> }

pub struct Face { .. }             // Arc<[u8]> + index, cheap to clone, Send + Sync
pub struct Instance { .. }         // Face at a size with options: features, script, language, letter space, embolden, slant, extend, colour, mapping
impl Instance {
    pub fn metrics(&self) -> FontMetrics;               // the font dimensions that XeTeX sets, ascent, descent
    pub fn shape(&self, text: &str, direction: Direction) -> Shaped;   // glyph ids, positions, clusters, width
    pub fn glyph(&self, id: u16) -> GlyphMetrics;       // width, height, depth, left and right side bearing, italic correction
    pub fn glyph_of(&self, c: char) -> u16;
    pub fn math(&self) -> Option<Math<'_>>;             // constants, italics correction, accent position, kerns, variants, assembly
}
/// For the PDF writer: a subset as CIDFontType0C or CIDFontType2 with widths and descriptor.
pub fn embed(face: &Face, glyphs: &BTreeSet<u16>) -> Result<EmbeddedFont, String>;
```

## Host

`Host` finds fonts: by file name through `Host::read` with a new `FileKind::OpenType`
(kpathsea formats `opentype` and `truetype`, and the project directory), by name through a
new method with a default that finds nothing. The daemon answers from an index of the system
font directories.

## Output

- The XeTeX profile writes PDF directly from the page model (`pdf/page.rs`); there is a new
  `PageOp` for glyph runs with font, glyph ids, positions, text and origins.
- `\special` is interpreted like xdvipdfmx does (`pdf:`, `x:`, `color`, `papersize`, ...)
  instead of `\pdfliteral` and the other pdfTeX primitives, which this profile does not have.
- With `Config` asking for DVI, the profile writes an XDV file equal to that of
  `xetex -no-pdf` to the byte. This is the strongest test of all layout.

## Comparison

`scripts/compare_tex_engine.py` gets `--format xelatex` / `--program xetex`: transcript and XDV
file against `xetex -no-pdf`, and with `--pdf` the page pictures against `xelatex`.
