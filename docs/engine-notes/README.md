# Engine notes

Working notes for unfinished parts of the TeX-compatible engine: what works, what is missing
(most important first), why it is built this way, and rules that were measured with the
installed programs. [The decision record](../adr-execution-core.md) has the gates, results and
known differences of the finished parts.

| Note | Subject | State |
| --- | --- | --- |
| [xetex-profile.md](xetex-profile.md) | Design of the XeTeX profile: characters, native fonts, host, output | Partly built, see the next three |
| [unicode.md](unicode.md) | 21-bit characters, UTF-8 input, strings, codes, primitives | Builds and restores plain and LaTeX. Tests Unicode codes, sessions and math characters |
| [opentype.md](opentype.md) | `crates/tex-opentype` | Names, metrics, single-direction shaping, MATH data, XDV and PDF embedding. Optional engine feature |
| [specials.md](specials.md) | `\special` as in xdvipdfmx, pictures | `pdf:`, `x:`, `color`, page size, XeTeX picture primitives. Gaps include tpic and PostScript |
| [pdftex.md](pdftex.md) | Rare features of pdfTeX | Magnification, font logs, statistics, threads, snapping, spaces and a deterministic timer |
| [index.md](index.md) | `crates/tex-index` | Daemon and browser integration. All 97 previous differences replayed successfully |
| [luatex.md](luatex.md) | Optional native LuaTeX profile | INITEX, `luatex.ini` and `lualatex.ini` reload, external modules, token scanners, list filters, explicit OpenType text, DVI and PDF |

## Order of work for the XeTeX profile

1. The core can build, save and reload `xetex.ini` and `xelatex.ini`. The
   format test covers plain, OT1, TU, `fontspec` and `unicode-math`.
2. `--features opentype` enables native fonts, queries, word nodes, XDV,
   PDF subsets, word hyphenation and previews with UTF-8 source ranges. Check more scripts,
   locale tailoring, dictionary breaks and mixed directions. Character-class token lists now
   apply to both native and TFM runs.
3. Unicode math characters and the OpenType MATH reader are available.
   All three style sizes support 256 families. The engine assembles delimiters,
   radicals and accents. Native scripts use the facing corners of the base
   and first script glyph. Device and variation adjustments remain open.
4. `\XeTeXpicfile`, `\XeTeXpdffile` and `\XeTeXpdfpagecount` have reference
   comparisons. More driver-specific specials remain.
5. The optional `xelatex` daemon feature uses system font directories and an
   explicit main-file directive. Automatic inference from other configuration
   files and diagnostics remains open. Keep the default engine unchanged.

The native `luatex` feature supports the [documented subset](luatex.md).
The installed `ltluatex` and `expl3` modules run over a restored plain format.
The distribution's `lualatex.ini` boots in a fresh process. Two article
checks use the kernel's OT1 fallback. A third selects native OpenType faces
with `luatex,opentype`. A separate INITEX check uses the installed
`luaotfload` request grammar. With `--lua-large-modules` a restored
LuaLaTeX format also initializes the installed loader, registers four
font callbacks, selects a TFM through `define_font` and packs a line
with `hpack_filter`. In a fresh job the first `\font` request can load an
explicit Latin Modern OpenType file through the installed callback. Its
821 glyph indices and dimensions, box dimensions, PDF text and page ink
match LuaHBTeX. Automatic family selection through the font database and
general node editing remain open. Profile selection remains explicit.

## Rules

- Knowledge comes from published programs and manuals and from runs of the installed programs.
  The sources of pdfTeX, XeTeX, xdvipdfmx, `etex.ch`, BibTeX and MakeIndex are not used.
- The 8-bit profile stays the same to the byte (`scripts/compare_tex_engine.py`) and loses at
  most 2 % of speed. The follow-up benchmarks in [unicode.md](unicode.md) meet the target.
- Everything builds for `wasm32-wasip1`, without C libraries, within the size budgets in
  `web/benchmarks`.
- A new field of the engine state must be listed in `tail.rs`; the compiler checks this. Decide
  there whether two states that differ in it can share later pages.
