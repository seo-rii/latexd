# Engine notes

Working notes for unfinished parts of the TeX-compatible engine: what works, what is missing
(most important first), why it is built this way, and rules that were measured with the
installed programs. [The decision record](../adr-execution-core.md) has the gates, results and
known differences of the finished parts.

| Note | Subject | State |
| --- | --- | --- |
| [xetex-profile.md](xetex-profile.md) | Design of the XeTeX profile: characters, native fonts, host, output | Partly built, see the next three |
| [unicode.md](unicode.md) | 21-bit characters, UTF-8 input, strings, codes, primitives | Works for INITEX programs with TFM fonts. Cannot make the plain or LaTeX format yet |
| [opentype.md](opentype.md) | `crates/tex-opentype` | Font requests and font names. No metrics, shaping, math or embedding |
| [specials.md](specials.md) | `\special` as in xdvipdfmx, pictures | `pdf:`, `x:`, `color`, page size. No `\XeTeXpicfile`, tpic, PostScript, `html:` |
| [pdftex.md](pdftex.md) | Rare features of pdfTeX | Object structure and gamma. No `\mag`, threads, snapping, spaces, clock |
| [index.md](index.md) | `crates/tex-index`, a MakeIndex | Works as a library, with rare differences from MakeIndex. Nothing calls it |

## Order of work for the XeTeX profile

1. The missing primitives, first `\Ucharcat`, and pattern tables for characters above 255, until
   `xetex.ini` and `xelatex.ini` make a format. Text in TFM fonts then works in whole documents.
2. Metrics and shaping in `tex-opentype`, compared with XeTeX glyph by glyph.
3. Fonts from `\font` in the engine: a font table with 8-bit and OpenType fonts, `\fontdimen`
   and the `\XeTeX...` queries that `fontspec` needs.
4. Native words as whatsit nodes, line breaking with them, hyphenation, character classes and
   `\XeTeXlinebreaklocale`.
5. XDV output of glyph runs. Then the comparison of whole documents with `xetex -no-pdf` tests
   all of the above.
6. The page operation for glyph runs, font embedding, the canvas renderer and source positions.
7. `\Umath...` primitives and math from the MATH table.
8. `\XeTeXpicfile`, `\XeTeXpdffile`.
9. The daemon: an index of the system fonts, a format for XeLaTeX, and the choice of the
   program from `% !TEX program`, `latexmkrc` or a `fontspec` error of the 8-bit profile.

LuaTeX documents need a Lua interpreter and the node and callback interfaces. Until then the
XeTeX profile can typeset those that use only `fontspec` and `unicode-math`, with a diagnostic.

## Rules

- Knowledge comes from published programs and manuals and from runs of the installed programs.
  The sources of pdfTeX, XeTeX, xdvipdfmx, `etex.ch`, BibTeX and MakeIndex are not used.
- The 8-bit profile stays the same to the byte (`scripts/compare_tex_engine.py`) and loses at
  most 2 % of speed. The step to 21-bit characters cost 3 %, see [unicode.md](unicode.md).
- Everything builds for `wasm32-wasip1`, without C libraries, within the size budgets in
  `web/benchmarks`.
- A new field of the engine state must be listed in `tail.rs`; the compiler checks this. Decide
  there whether two states that differ in it can share later pages.
