# OpenType fonts: `crates/tex-opentype`

State, open work, decisions and measured rules. The crate implements the section "Library
crate" of [the design](xetex-profile.md).

Reference: XeTeX 0.999995 (TeX Live 2023/Debian), HarfBuzz 8.3.0, FreeType 2.13.2, ICU 74.2,
fontconfig 2.15. All facts below come from black-box runs, except where it says "untested".

A probe runs `xetex -ini -etex -no-pdf` on a few lines, with a private fontconfig setup and small
TrueType fonts made for the question, and reads the transcript or the XDV file.

## 1. Done

The library resolves OpenType and TrueType requests, measures glyphs, and shapes one
directional run at a time. It includes the punctuation substitutions of `tex-text`.
The optional `opentype` feature in `tex-engine` adds font loading, queries,
native words, XDV and embedded PDF output to the XeTeX profile. Default and WASI builds
leave the feature off.

### Engine

- A bracketed request like `\font\F="[lmroman10-regular.otf]" at 10pt` reads the
  file through the host. The existing `FileKind::TrueType` already searches both
  TrueType and OpenType trees. The engine records the full read for session invalidation.
- For a name without brackets, the engine tries a TFM first. If none exists,
  `Host::find_font` resolves a family, full or PostScript name. The default returns
  no match. `NativeHost` builds its index lazily from the TeX trees and shares
  it for their lifetime. The daemon also adds the system directories.
- Native fonts reuse the font table for `\fontname`, `\meaning`, `\fontdimen`,
  `\hyphenchar` and `\skewchar`. Definitions with the same canonical name,
  options and size share parameter changes. Snapshots share immutable file
  data. A format containing a native font is rejected on `\dump`.
- `\iffontchar` tests for a nonzero glyph, while the four `\fontchar...`
  measures use glyph zero for a missing character. Queries include the font
  type, character range, glyph count, character-to-glyph mapping, glyph names
  and bounds, and the counts and tags of scripts, languages and features.
  OpenType fonts report zero AAT/Graphite features and variations.
- A native word holds its original text, source origins and positioned
  glyphs in a shared table. The word occupies a sized whatsit in a box or
  paragraph. Spaces are regular TeX glue. Adjacent text can shape together
  across a group boundary or an assignment. Copies have independent table
  entries, so unboxing and extending one copy leaves the others intact.
- Use `--xdv` with `texrun`. Native font definitions carry the resolved path,
  face index, size, color and transforms. `\XeTeXuseglyphmetrics` uses the
  ink of the placed glyphs for height and depth. `\XeTeXgenerateactualtext`
  includes the mapped text as UTF-16 in XDV.
- Full PDFs and standalone preview pages embed positioned glyphs in Type 0 fonts.
  TrueType and CFF subsets share a CID map per face within a document.
  ToUnicode and ActualText preserve text across ligatures and reordered clusters.
  Source boxes track UTF-8 input ranges. Embedding restrictions are checked before
  writing the font. Only standalone static TrueType can be embedded whole when
  subsetting is forbidden. Unsupported outlines and restricted embedding fail the
  export, including fallible single-page rendering.
- Run the engine tests with
  `cargo test -p tex-engine --features opentype --test opentype --test native_embedding`.
  These include synthetic TrueType and CFF fonts. To compare
  transcripts and XDV files on a TeX Live installation with Latin Modern, run

```sh
cargo build -p tex-engine --features opentype --example texrun
python3 scripts/compare_tex_engine.py --program xetex \
  --binary "${CARGO_TARGET_DIR:-target}/debug/examples/texrun" \
  crates/tex-engine/tests/opentype/glyphs.tex \
  crates/tex-engine/tests/opentype/queries.tex \
  crates/tex-engine/tests/opentype/words.tex
```

### Library

Public interface so far:
- `FontRequest { place, options }`, `FontRequest::parse(&str) -> Option<Self>` (text without quotes).
- `FontPlace::File { name, index }`, `FontPlace::Name { name, bold, italic, optical_size: Option<f64> }`.
- `Options { suffix, renderer, script: Option<Tag>, language, features: Vec<(Tag, u32)>, mapping,
  color: Option<[u8;4]>, letter_space: f64, extend: i32, slant: i32, embolden: f64, vertical, shaper,
  unknown: Vec<String> }`. `features` has HarfBuzz values already (`-t` 0, `+t` 1, `+t=n` n+1).
  `suffix` is what `\fontname` shows after the font name. `unknown` is for the warning
  "Unknown feature `ITEM' in font `FULLNAME'."
- `FontIndex`: `add(path, bytes)`, `add_from(path, Read+Seek)`, `add_directory(&Path)`,
  `find(name, bold, italic, size_sp) -> Option<FoundFont>`, `find_place(&FontPlace, size_sp)`
  (uses `/S=` if given), serde `Serialize`/`Deserialize`. Size 0 means "no size given".
- `FoundFont { path, index, full_name, design_size }`; `Tag` (four bytes, `number()` for the
  primitives of XeTeX, `From<u32>`).
- `Face::new(Arc<[u8]>, index) -> Option<Face>` validates the shared file. The face
  exposes its data and index, design size, character range, glyph count,
  glyph names, inverse name lookup, script, language and feature queries.
- `Instance::new(face, size_sp, options)` computes `metrics()` once. The eight
  parameters have indices 0 through 7. `glyph_of(c)` maps a Unicode scalar to
  its glyph index, with zero for a missing character. `glyph(id)` gives the
  advance and raw ink bounds, `character(c)` the adjusted TeX measurements.
- `shape(text, direction)` accepts logical UTF-8 text and `Direction::Auto`,
  `LeftToRight` or `RightToLeft`. It returns the advance and visual-order
  glyphs with scaled point positions and UTF-8 byte offsets in the original text.
  Split mixed-direction text before shaping. The first plan is shared across
  clones of an instance for runs with the same script and direction.

`examples/probe.rs` answers JSON questions (`file`, `directory`, `names`, `find`, `measure`).
To compare a known face with the installed XeTeX, run from the repository root:

```sh
python3 scripts/compare_tex_opentype.py fontdimen boxes shape \
  --font "$(kpsewhich lmroman10-regular.otf)"
```

Repeat `--font` to add files, or use `--fonts DIR` for a directory and
`--every N` to sample its members. The script compares each face at three
sizes. One trial disables kerning and ligatures and another enables letter
spacing, extension and slant. The text is `AVoffice`. Each `boxes` trial
compares the word box and nine individual characters. The `shape` trial
checks the width, each glyph ID and every position in the XDV run.

### Explicit glyphs

`\XeTeXglyph` takes a number from 0 through 65535 in a native font.
It starts a paragraph in vertical mode. In math mode or with a TFM
font it reports an error before reading the number. A glyph is separate
from both neighbouring words. Its advance ignores extension and letter
spacing. Its italic correction includes extension but no letter spacing.
`\XeTeXuseglyphmetrics` selects ink bounds in place of ascent and descent.

Even with `\XeTeXgenerateactualtext` set, XDV uses opcode 253 for the
glyph. A four-page comparison with TeX Live 2023 matched all 980 bytes
and the transcript. Direct PDF output preserves the command's source
position and uses the font's character map for text extraction when possible.
An out-of-font glyph number stays intact in XDV. Direct PDF output uses
the missing glyph so the font subset remains valid.

### Word breaks

Automatic hyphenation uses the first letter run of up to 63 Unicode
scalars after glue. The run must be horizontal with ascending clusters.
Explicit breaks, literal hyphens and `tex-text` dashes can also split a
word. Shaping is repeated on the chosen parts at packing time so a ligature
can re-form across an unchosen break. Source positions refer to the input
scalars. Math glyphs are excluded. Ten test pages matched 3,648 XDV bytes
against both reference installations. English, French and German
`\showhyphens` checks also matched in the larger installation.

A nonempty `\XeTeXlinebreaklocale` enables the Unicode line breaking
algorithm from the optional pure Rust `unicode-linebreak` crate. The
setting is global, survives format loading, and is checked before
reusing later pages. An empty quoted name disables it. Native runs
in paragraphs are split before shaping, preserving UTF-8 byte origins.
An explicit `\hbox` keeps its run intact.

At an internal opportunity, insert `\XeTeXlinebreakpenalty` followed
by `\XeTeXlinebreakskip`. Omit zero glue. Omit a zero penalty only
when the glue itself permits the break. The test in `linebreaks.tex`
checks logs and XDV for Latin text, punctuation and mixed Korean and
Chinese text. The Latin Modern fixture checks node boundaries even
for characters missing from that font. It does not verify CJK glyph
appearance.

The OpenType profile tailors break opportunities for small kana, selected
wide brackets, punctuation and numeric symbols. Japanese and Korean defaults
permit additional kana breaks. Chinese and English default to strict behavior.
ICU-style `@lb=` and BCP 47 `-u-lb-` keywords select strict, normal or loose
rules. The setting survives a format round trip. Old modes 0 and 1 still
mean disabled and strict. Rebuild an old format to pick up a tailored locale.
General ICU equivalence and dictionary-based breaks remain open.

Shaping keeps recognized variation sequences together. When a font contains
the base glyph but lacks a requested variation, the selector is omitted
without changing the byte offsets of subsequent input. In a TeX Live 2023
comparison, XDV matched for 40 mixed-script paragraphs, 24 Japanese and
Chinese paragraphs in Droid Sans Fallback, 8 variation mapping examples and
45 other selector and default-ignorable tests.

### Korean paragraph regression

The separate `opentype/korean/paragraphs.tex` fixture uses Nanum Gothic
at 12 pt with 120, 140 and 240 pt paragraphs. It sets the line penalties
and fill glue explicitly. Bare INITEX defaults allowed both programs to
run past the page edge in the narrow case, so a comparison alone did
not establish that the entire text was visible.

With `fonts-nanum` 20250212-1 and TeX Live 2023, the three pages matched
all 3,812 XDV bytes and the extracted text. At 120 dpi, one of 4,182,516
grayscale samples differed by more than 64 levels. CI checks XDV and
requires a nonempty result. To repeat the PDF check on Debian or Ubuntu
with `fonts-nanum`, Poppler and `pypdf`, run

```bash
cargo build --locked -p tex-engine --features opentype --example texrun
nanum=$(dpkg-query -L fonts-nanum | grep '/NanumGothic\.ttf$')
MKTEXTFM=0 python3 scripts/compare_tex_engine.py --program xetex \
  --binary target/debug/examples/texrun --with-file "$nanum" \
  --pdf --resolution 120 crates/tex-engine/tests/opentype/korean/paragraphs.tex
```

### Mathematical fonts

`Face::math` returns design units and `Instance::math` scaled points.
The table provides constants, glyph italic corrections, top accent positions,
kern tables, extended shapes, horizontal and vertical variants and assemblies.
`tex-engine` sets `\fontdimen` 9 through 65 from the constants. Entry 9
contains 65. Entries 10, 11 and 65 are percentages. Horizontal extension
does not change these parameters. In formulas the engine reads the MATH
constants directly, as packages can overwrite the equivalent classic
font parameters. It places individual glyphs and script alternates, uses
the script shifts, axis and fraction metrics, and can select larger
delimiter variants. Native accents use the top attachment positions.
Radical rules use the math font's thickness and clearance. The pre-display
width calculation counts native words in the preceding line.

When the largest vertical variant is too small, delimiters and radical
signs use the font's assembly. Repeat each extender equally, counting
the full advances and the least possible overlap at each joint. A joint
with a zero connector needs no overlap. In the vertical box the pieces
run from top to bottom. Their ink bounds determine the natural height.
Negative glue between pieces stretches from full overlap to the minimum
permitted by the connectors. Each piece keeps the source position of
the delimiter and has zero horizontal advance during shipping. A radical
uses the underside of its rule as the reference point. If an assembly
cannot grow to the target or needs more than 65,535 pieces, the engine
keeps the largest complete variant.

For a Unicode accent the original nucleus determines the target width
before scripts are added. The engine uses the widest variant that fits,
then a horizontal assembly when the nucleus exceeds the last variant.
The pieces run left to right with their measured advances. A zero-width
box holds the resulting row so that the nucleus determines the width
of the formula. A missing top attachment defaults to half the glyph
advance, rounded down in design units before scaling. With
`\Umathaccent bottom` the mark sits below the nucleus, preserving its
baseline. The optional `fixed` keyword disables sizing in either position.
The MATH table gives separate clearances for superscripts, subscripts
and pairs of scripts.

For a native base glyph and a script starting with a math glyph, XeTeX
compares the facing corner kerns at two heights. For a superscript those
heights are the top of the base and the bottom of the script. For a
subscript they are the bottom of the base and the top of the script.
The engine adds the two kerns at each height and uses the greater sum.
It converts the vertical shift to whole design units of the base and
scales the script kern by the ratio of font sizes. In a pair the subscript
determines the kern before the two scripts. The superscript stays at the
base glyph's italic correction. A box or rule in place of either glyph
receives no corner kern.

Device and variable adjustments remain open.

## 2. Checks

- Against TeX Live 2023, 57 MATH fonts at three sizes and option sets
  matched all 9,747 font parameters from 9 to 65.
- Vertical construction checks against XeTeX 0.999995 covered 68 pages
  each in Latin Modern Math, STIX Two Math and XITS Math. All 204 pages
  matched byte for byte in XDV. At 120 dpi, the Latin Modern Math direct
  PDF differed from the xdvipdfmx rendering by more than 64 gray levels
  in one of 94,803,696 samples. The self-contained `math_assembly` tests
  use a small font with unequal part widths and advances.
- Across the same three fonts, 68 upper and 68 lower accent pages per
  font matched the TeX Live 2023 XDV byte for byte. The 68 upper accent
  pages in Latin Modern Math had no sample differing by more than 64
  gray levels from xdvipdfmx at 120 dpi.
- In XITS Math and STIX Two Math, 45 pages per font with scripts at
  7 pt on 10 pt bases matched the TeX Live 2023 XDV byte for byte.
  The synthetic `math_assembly` cases also check the positions of both
  scripts in a pair when one of them crosses a kern threshold.
- A separate embedding sweep of 2,288 faces embedded 2,283.
  Five were rejected by font permissions. Raster comparisons covered
  92 cases. The six-page native word fixture also passed against xdvipdfmx.
- The two-page `unicode-math` fixture matched the reference XDV. Comparing
  the direct PDF with the XDV rendered through xdvipdfmx at 120 dpi found
  no grayscale differences above 64 levels.
- The default TU article in `compare_xetex_formats.py` matched all 2,800
  XDV bytes. At 100 dpi in grayscale, its first PDF page matched exactly.
  On page two, 120 of 967,590 samples differed by at most 64 levels. Poppler
  extracted `ff` in place of the single U+FB00 ligature in the reference.
  XDV equality does not imply identical PDF streams or extracted text.

- Engine comparison with XeTeX 0.999997 on TeX Live 2025/Debian. In a
  local sweep of 1,975 OpenType and 313 TrueType files, 11,440 query groups
  matched (character range and glyph count, glyph names and indices,
  scripts, languages, features). The two engines also agreed on 54 named
  requests from the Latin Modern families and rejected a font with a
  truncated horizontal metrics table.
- For each of those 2,288 files the engine shipped `AVoffice` at 10pt
  with `\XeTeXuseglyphmetrics` first off and then on. All 4,576 box
  dimensions matched. Each of the eight batches produced byte-identical
  XDV. The checked-in comparison programs above exercise mixed
  TFM and native fonts, transforms, grouping, copying, missing characters,
  a paragraph and actual text.
- `cargo test -p tex-opentype`: 26 passed. `cargo clippy -p tex-opentype --all-targets -- -D warnings`: clean.
  `cargo fmt --check -p tex-opentype`: clean. `cargo build --release --target wasm32-wasip1 -p tex-opentype --lib`: ok.
- XeTeX 0.999997 (TeX Live 2025/Debian), 1,978 installed faces after filtering
  duplicate PostScript names. All 5,934 sets of parameters, 59,340 box and
  character comparisons and 5,934 complete glyph runs agree for the three
  trials above. Each face had its own XeTeX invocation. The full comparison
  ran six of those in parallel. These are library comparisons. They do not
  exercise engine nodes, PDF output or complete XeLaTeX documents.
- `scripts/compare_tex_opentype.py names`: 10649 requests over the installed fonts; 10635 to 10639 equal,
  10 to 14 different in three runs. All different ones are in families where two fonts have the same
  style name (Fira Mono "Medium" twice, Theano, Nimbus Mono); XeTeX takes the one that fontconfig
  lists first, and that order changes from run to run.
- Randomly generated families: 20000 of 20000 answers equal
  (regular, /B, /I, /BI of 5000 families).
- Speed: `add_directory` for 2209 fonts 0.06 to 0.09 s with a warm file cache (169 fonts: 0.015 s).
  The index as JSON is 0.7 MB. A cold cache was not measured.

## 3. Missing, by priority

1. Test more combining marks, vertical fonts with their own metrics, complex
   scripts and mixed-direction text. Only single-direction runs are implemented.
2. Compare the shaping backends on the same inputs (section 4). Graphite,
   explicit shaper selection and arbitrary language tag conversions are open.
3. A TECkit reader for user-supplied mappings (section 5.6).
4. OpenType math layout, device and variable font adjustments.
5. Vertical fonts, CFF2 and vertical PDF metrics.
6. Variation axes, interword
   shaping, mixed directions and additional fontconfig rules.
7. Size of a future browser module with these optional features.

Known gaps in what exists:
- Type 1 fonts (.pfb, .t1) are not indexed. XeTeX finds them by name ("Bitstream Charter", "Utopia/B",
  "Nimbus Roman" -> X11/Type1/NimbusRoman-Regular.pfb).
- For fonts with equal PostScript names the first added wins (`add_directory` sorts by path); XeTeX takes the
  first one in the order of fontconfig, which is not reproducible.
- XeTeX decides among the fonts it has seen so far in the run (section 5.2). The index always answers as
  if all fonts were seen. Only odd families are affected.
- Untested against XeTeX: `[a]b]`, `[file:abc]`, `+x=1` with a tag shorter than four letters, `+t=-2`.

## 4. Decisions and reasons

- The index reads name, OS/2, head, post and the feature "size" with 4 KB blocks instead of a memory map:
  no `unsafe`, works for bytes and for files, fast enough.
- The first implementation uses rustybuzz 0.20.1 + ttf-parser 0.25.1 for size. wasm32-wasip1 release, opt-level "s" for
  dependencies, stripped, raw/gzip bytes: empty program 71372/28542; rustybuzz 703521/260296;
  rustybuzz+ttf-parser 712357/263088; harfrust 1001683/344101; harfrust+ttf-parser 1118478/391334;
  harfrust+skrifa 1335044/456911; ttf-parser boxes 188160/75202; skrifa outlines 543636/187987.
  rustybuzz is HarfBuzz 10.0.1 (without the Arabic fallback shaper), harfrust 0.16.2 is HarfBuzz 15.2, XeTeX here has 8.3.0.
  The comparative corpus run with harfrust is still open. The budget (web/benchmarks/tex-engine-cost-budget.json) is
  3200000 raw / 1100000 gzip / 850000 brotli for the whole engine module.
- The parsed font borrows an immutable byte slice for the duration of each query.
  Only the file data and the first shape plan need to outlive a call.
- subsetter 0.2.6 without the feature `variable-fonts` needs only rustc-hash; it turns SID fonts into CID
  fonts and has no CFF2. With the feature it pulls skrifa, write-fonts and kurbo.
- Test fonts are built by the tests (see `TestFont` in index.rs), so there are no licence questions. For variable fonts:
  crate font-test-data 0.6.0 (MIT or Apache-2.0), or the installed JunicodeVF for scripts.
- Clippy of Rust 1.100 wants `as_chunks`; it is stable since 1.88, CI uses 1.94.

## 5. Facts from black-box probes

Set `MKTEXTFM=0` for every xetex run: a name that is not found otherwise starts mktextfm and hangs.
INITEX has no `\space`. A run that is stopped leaves no XDV.

### 5.1 Grammar (implemented and tested in request.rs)
- Names are case-sensitive. `[f]`, `[f.otf]`, `[f.otf:0]` work; an index out of range is "not found". /B /I have no effect for files.
- After `/`: `AAT`, `ICU`/`OT`, `GR` at the start choose the renderer (rest ignored, ICU is shown as /OT); `S` with optional `=`
  and digits is the optical size (last wins, 0 or invalid = none); else B and I are read until the first other letter
  (`/Bold` = bold, `/XB` = nothing).
- `\fontname`: "FULLNAME" + renderers + `:` + options as written (nothing if empty); bracketed names stay as given.
  ` at SIZE` follows if the size is not the design size.
- Separators `;` `:` `,`; one is skipped, then blanks: `::x` no warning, `;;` one "Unknown feature `'".
- Known: `+..`, `-..`, script=, language=, mapping=, letterspace=, extend=, slant=, embolden=, shaper=, vertical, and
  color= with 6 or at least 8 hex digits. Unknown: `smcp`, `kern=0`, `Script=`, key without `=`, `color=` with 7 digits.
- Variation settings do not exist in this XeTeX: JunicodeVF-Roman with `:wght=700`, `:weight=700`, `:wdth=112.5` gives
  "Unknown feature" and the same glyph widths; `:+wght=700` is taken as a feature without effect.
- `+tag=n`, font antpoltltexpd-regular.otf, text `a1fi`, glyph of "1": plain 83; `+aalt`, `=0`, `=`, `=x` 1047; `=1`, `=1.9`,
  `+aalt =1` 1046; `=2` 509; `=3` 507; `=-1` 83 while the single substitutions stay on; `-aalt=2` off; `+ aalt` nothing; only four letters
  count (`+aaltx=1` = `+aalt=1`). For +/- of the same tag the last wins.
- Numbers: blanks, sign, digits and point; no exponent; rubbish = 0; 16.16 is trunc(x*65536+0.5), so -1 -> -65535.
- XDV flags: colour always sets 0x200 (no alpha = FF); extend=1, slant=0, embolden=0 set no flag.

### 5.2 Finding fonts (implemented in index.rs)
- Names used: platform 0; platform 1 only with encoding 0 and language 0; platform 3 all. IDs 18, 21, 22, 3 are ignored.
  Families = ID 16 or else 1; styles = 17 or else 2; full = 4 or else the PostScript name; Mac records come first, and
  the first full name is shown by `\fontname`.
- PostScript name: Windows before Mac; among Windows the last English one. A font without it is not found at all.
- Order: full name; `Family-Style` split at the first hyphen (family "H-K" style "L" is not found as `H-K-L`); family; PostScript
  name. In a family, the member whose PostScript name equals the family name goes before the regular one.
- Regular member: the only font with fsSelection bit 6; else the style names Regular, Plain, Normal, Roman in this order; else
  smallest distance to weight 80, width 100, slant 0 (yes, 80 and 100 against raw OS/2 values).
- Distance = |weight| + (d = |width class|, d < 10 ? 200 d : d) + 2 |slant|, slant = trunc(1000 tan(italic angle)); ties go to the first style name in byte order.
- /I goes first, then /B. Exact steps: `italic_member`, `bold_member` in index.rs.
- Optical size: only the feature "size" of GPOS counts, not OS/2 version 5. Candidates have the same non-zero subfamily id; weight,
  slant and flags do not count (first in style order wins). Size in PostScript points: with ranges 6-9.5 and 9.5-14, 9.5356pt takes the
  first and 9.53565pt the second (9.5*72.27/72 = 9.535625). In a gap the nearer end wins. It applies to full and PostScript names too.
  Without a size, or with `scaled`, no other member is chosen.
- Design size = size of the feature * 72.27/72 (10 -> 10.0375pt, 8 -> 8.03pt); 10pt without a valid feature.
- The state of the run counts: font d has families G2,G1, e has G1 (bold), f has G2 (bold). `G1/B` alone finds d; after
  `G2/B` it finds f. Likewise family G against a font of
  family H whose PostScript name is G: `G` alone finds the family member, after `H` it finds the font of H.
- Noto Color Emoji (only bitmaps) is not found.

### 5.3 Metrics
- XeTeX 0.999997 lists scripts and language tags from GSUB. Language counts
  include the GPOS entry at the same script index. Junicode and Libertinus
  have different script orders in those tables. Feature queries resolve
  the script by tag in each table, with GSUB features first.
- `\fontdimen` 1 slant, 2 space, 3 = space/2, 4 = space/3, 5 x-height, 6 size, 7 = space/3,
  8 cap height. Parameters 9 to 65 have not been checked.
- In XeTeX 0.999997, the horizontal header supplies ascent and descent unless
  the OS/2 table selects typographic metrics. Descent is negated after conversion.
  An absent character uses glyph zero, including the character for a space.
- The glyph bounds measure the ink. The character height snaps to zero, cap
  height or x-height within 0.04 em, and depth snaps to zero within that
  distance. The character's italic correction includes the right overhang and
  letter spacing. For the upright "f" of Latin Modern Roman 10 at 10pt, the
  overhang is 33,422 scaled points.
- The right side bearing subtracts the scaled right bound from the scaled
  advance before conversion to an integer. Fractional control points of CFF
  outlines round down to whole font units. The library estimates floating-point
  accumulation error from the control points to distinguish nearly integral
  coordinates on long paths. This approximation can disagree on other outlines.

### 5.4 Positions
- A glyph query rounds the signed right side bearing. Explicit italic
  correction at the end of a word rounds the positive overhang instead.
  The distinction can change the width by one scaled point. For the depth
  of a word, the bottom coordinate is rounded before negation.
- Shaping is done in font units. x of glyph i = trunc(f32(f32(units*size_pt)/upem)*65536 + 0.5), units = integer sum of the
  advances, single precision after each operation. 2400 of 2400 positions and 40 of 40 widths equal.
- Letter space: trunc(value/100*size) sp before each glyph after the first
  with a nonzero advance. The width includes these additions.
- The extension factor is applied before conversion to a scaled point. The
  16.16 number written into the XDV font definition can lose precision.
- `embolden` is written as value*size/100 in 16.16. extend= (0) gives width 0.
- Not studied: marks with letter space, vertical, mixed directions in one word, detection of script and language.

### 5.5 XDV
- DVI id 7. 252 define font: k[4] size[4] flags[2] namelen[1] path index[4]; then rgba[4] if 0x200, extend[4] if 0x1000,
  slant[4] if 0x2000, embolden[4] if 0x4000; 0x100 = vertical.
- 253 glyphs: width[4] n[2] (x[4] y[4])*n gid[2]*n. 254: length[2] UTF-16 text, then the same.

### 5.6 Mappings
- `tex-text.tec` is NOT installed here ("Font mapping `tex-text.tec' for font ... not found.").
  To compare, compile an own map with `teckit_compile` (Debian package teckit) and give its path.
  Content by documentation: `--` `---` `'` `''` `"` `` ` `` ``` `` ``` ``!` `` ``?` `` `,,` `<<` `>>` -> – — ’ ” ” ‘ “ ¡ ¿ „ « ».
- The binary format is public (TECkit_Binary_Format.pdf in the TECkit package): header `qMap`/`zQmp` (zlib), version 0x00030000,
  forward tables of kind B->B, B->U, U->B, U->U and normalization passes, page maps, string rules. So it can be read completely.
- Test files: /usr/share/texlive/texmf-dist/fonts/misc/xetex/fontmapping/polyglossia/*.tec with .map sources, fonts/map/dvips/greektonoi/greektonoi.tec.

### 5.7 Fonts for the comparison
2207 OpenType files: 1818 CFF, 388 glyf, 7 CID-keyed, 69 with MATH, 46 vertical metrics, 19 VORG, 69 kern, 2 variable
(JunicodeVF). Scripts: FreeSerif/FreeSans (Devanagari and more), Loma (Thai), IPA Gothic, WenQuanYi Zen Hei (ttc, 3 fonts),
Droid Sans Fallback, DejaVu (Arabic), Unifont.
