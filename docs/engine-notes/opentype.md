# OpenType fonts: `crates/tex-opentype`

State, open work, decisions and measured rules. The crate implements the section "Library
crate" of [the design](xetex-profile.md).

Reference: XeTeX 0.999995 (TeX Live 2023/Debian), HarfBuzz 8.3.0, FreeType 2.13.2, ICU 74.2,
fontconfig 2.15. All facts below come from black-box runs, except where it says "untested".

A probe runs `xetex -ini -etex -no-pdf` on a few lines, with a private fontconfig setup and small
TrueType fonts made for the question, and reads the transcript or the XDV file.

## 1. Done

Font requests and the font index for OpenType and TrueType files exist. Metrics, shaping, mappings,
math and embedding have NO code yet. For those there are only the facts in section 5.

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
Additions to the design: `find_place`, `add*`, `Tag`, `Options::suffix/unknown`.

`examples/probe.rs` answers JSON questions (`file`, `directory`, `names`, `find`);
`scripts/compare_tex_opentype.py [names] [--every N] [--show N] [--fonts DIR]` drives it. New checks
go into the table `CHECKS` of the script.

## 2. Checks

- `cargo test -p tex-opentype`: 18 passed. `cargo clippy -p tex-opentype --all-targets -- -D warnings`: clean.
  `cargo fmt --check -p tex-opentype`: clean. `cargo build --release --target wasm32-wasip1 -p tex-opentype --lib`: ok.
- `scripts/compare_tex_opentype.py names`: 10649 requests over the installed fonts; 10635 to 10639 equal,
  10 to 14 different in three runs. All different ones are in families where two fonts have the same
  style name (Fira Mono "Medium" twice, Theano, Nimbus Mono); XeTeX takes the one that fontconfig
  lists first, and that order changes from run to run.
- Randomly generated families: 20000 of 20000 answers equal
  (regular, /B, /I, /BI of 5000 families).
- Speed: `add_directory` for 2209 fonts 0.06 to 0.09 s with a warm file cache (169 fonts: 0.015 s).
  The index as JSON is 0.7 MB. A cold cache was not measured.

## 3. Missing, by priority

1. `Face` (Arc<[u8]> + index, cheap clone, Send + Sync) and `Instance`: `metrics`, `glyph`, `glyph_of`.
   First verify the formulas of section 5.3 on many fonts.
2. `Instance::shape` with rustybuzz or harfrust; choose by running both over the corpus (section 4).
   Then letter space, extend, slant, embolden, vertical, script/language detection, right to left.
3. Mapping `tex-text` built in, then a TECkit reader (section 5.6).
4. `math()`: constants, italics correction, accents, extended shapes, kern info, variants, assemblies.
5. `embed()`: CIDFontType0C / CIDFontType2 subsets, widths, vertical metrics, descriptor, ToUnicode; check with
   mutool, pdftoppm, pdftotext.
6. Checks "shape", "fontdimen", "boxes" in `scripts/compare_tex_opentype.py` (needs a reader for XDV files).
7. Small queries that fontspec and unicode-math need: the script/language/feature tags, glyph name and index,
   character range, axes (`\XeTeXOTcountscripts` ... `\XeTeXcountvariations`).
8. Final wasm size.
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
- Leaning to rustybuzz 0.20.1 + ttf-parser 0.25.1 for size. wasm32-wasip1 release, opt-level "s" for
  dependencies, stripped, raw/gzip bytes: empty program 71372/28542; rustybuzz 703521/260296;
  rustybuzz+ttf-parser 712357/263088; harfrust 1001683/344101; harfrust+ttf-parser 1118478/391334;
  harfrust+skrifa 1335044/456911; ttf-parser boxes 188160/75202; skrifa outlines 543636/187987.
  rustybuzz is HarfBuzz 10.0.1 (without the Arabic fallback shaper), harfrust 0.16.2 is HarfBuzz 15.2, XeTeX here has 8.3.0.
  Not decided: the corpus comparison is not done. The budget (web/benchmarks/tex-engine-cost-budget.json) is
  3200000 raw / 1100000 gzip / 850000 brotli for the whole engine module.
- rustybuzz::Face borrows its data; `self_cell` 1.3.0 (Apache-2.0 or GPL-2.0) solves it. Cache shape plans by
  direction, script and language.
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
- `\fontdimen` of Latin Modern Roman 10 at 10pt: 1 slant, 2 space, 3 = space/2, 4 = space/3, 5 x-height, 6 size, 7 = space/3,
  8 cap height. `\fontcharic` of an upright "f" is its overhang at the right (0.50998pt). Not verified on other fonts; 9 to 65 not looked at.

### 5.4 Positions
- Shaping is done in font units. x of glyph i = trunc(f32(f32(units*size_pt)/upem)*65536 + 0.5), units = integer sum of the
  advances, single precision after each operation. 2400 of 2400 positions and 40 of 40 widths equal.
- Letter space: trunc(value/100*size) sp for each glyph before the one at hand; the width has n-1 of them.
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
