# Rare features of pdfTeX

What the engine still lacks compared with pdfTeX 1.40.25, and the rules for it. The rules come
from published manuals and black-box runs of the installed program, never from its sources.

The PDF writer produces the same object structure as pdfTeX, and a tool compares PDF files object
by object. The remaining differences are listed below.

## Done

* `pdf_primitives.tex` checks definition and meaning for 552 names shared by
  the two reference versions, plus an undefined control sequence. A unit test
  compares the probe list to the registered names for `Program::PdfTex`.
* `\pdfelapsedtime` starts at zero and advances one tick per read.
  `Config::timer_step` changes the increment, including zero for a frozen
  clock. `\pdfresettimer` restarts it independently of the document date.
  A host may supply monotonic ticks instead. The tests compare ordering
  against pdfTeX and verify exact increments, reset and replay in the engine.
* Interword and fake spaces: the two switches run during shipping and persist
  across pages. The engine checks the gap on the same baseline against the
  current font dimensions. A non-expanded font with `/space` at 32 in its
  encoding can supply the glyph. Otherwise the first insertion loads
  `pdftexspace` or the chosen `\pdfspacefont` at its design size. The space
  keeps the next glyph at the TeX position. The page digest includes these
  glyphs and tail reuse checks the switch and font numbers.
* Font map and file names: pdfTeX loads its default map on demand and applies
  `\pdfmapfile` and `\pdfmapline` immediately. The transcript lists maps,
  encodings and embedded font files, including full fonts and subsets. A
  deferred preview skips the final file list. `pdf_map.tex` checks the timing
  of duplicate, replacement, invalid entry and missing file warnings. The
  offline file test uses bundled fonts and an in-memory encoding so paths
  in the reference installation are unnecessary.
* Grid snapping: `\pdfsnaprefpoint` survives page boundaries. Vertical boxes honor
  `\pdfsnapy` and `\pdfsnapycomp` at shipout. Consecutive compensations share one
  lookahead and account for the glue set in the enclosing box. A zero-width grid is
  ignored. The engine checks the reference point when reusing an unchanged tail.
* Article threads: `\pdfthread`, `\pdfstartthread`, `\pdfendthread`, thread actions and
  missing targets. The page and its preview digest carry the beads. Each PDF closes
  its own circular lists. A running article ends at the page boundary.
* The PDF transcript reports the final object counts from the cross-reference table,
  named destinations, and extra memory for object records and font code tables. This
  includes jobs with no pages. A deferred preview has no final file to report.
  Object streams can also be uncompressed. At levels 1 and 2 the information dictionary
  stays outside the object stream, and at level 3 it joins the other dictionaries.

* Magnification: pdfTeX checks `\mag` at shipout. The page records a non-unit
  magnification for its content matrix, sheet size, annotation rectangles and
  destinations. Forms stay in their own coordinates. The preview and its source
  positions use the physical size. The digest distinguishes magnified pages and
  preserves the existing keys at `\mag=1000`.
* Writer (`src/pdf/output.rs`): page tree and name tree with 6 entries per node; outline titles
  and actions, `/Widths`, encodings, form resources and palettes are objects of their own;
  `/ProcSet` lists only what is used; `/F<n>` numbers of the engine fonts; `/Widths` with one
  decimal, and positions computed with these rounded widths; `/CharSet`, `/XHeight`, `/Ascent`,
  `/CapHeight`, `/Descent` from the TFM file, `/StemV` from `StdVW`; `/Trapped /False` in Info;
  one shared transparency group for all pages with transparent bitmaps; `\pdfdecimaldigits` also
  for MediaBox and BBox.
* Parameters: `\pdfomitcharset`, `\pdfomitprocset`, `\pdfsuppressptexinfo` (bits 2, 4, 8 for
  included pages: `/PTEX.FileName`, `/PTEX.PageNumber`, `/PTEX.InfoDict`).
* PNG: 16 bits are reduced to 8 (high byte) for PDF < 1.5 and kept from 1.5 on, also with
  transparency (the mask always has 8 bits); `/Predictor 10`; `\pdfimageapplygamma`,
  `\pdfgamma`, `\pdfimagegamma` with the `gAMA` and `sRGB` chunks.
* Fonts, encodings and included files are shared by path in the output (before: by the address
  of the data).
* Tool: `cargo run -p tex-engine --example pdfdump -- WANT.pdf GOT.pdf`, code in
  `tests/pdf_dump/mod.rs` (`describe`, `same_line`); `scripts/compare_tex_engine.py --pdf
  --objects` uses it. Objects are numbered by walking from the trailer, contents are interpreted
  (each glyph with font and position, rules, other operators with the matrix), tolerance 0.021.
* Offline PDF checks in `tests/programs.rs`: `--record-pdf` runs the comparison above and
  writes the reference description to `NAME.pdf.txt` alongside a test only if the outputs
  agree and the reference is a PDF. This leaves the transcript and DVI tests independent.
  The host uses bundled TFM and Type 1 files and a map for `cmr10`. Programs with installed
  font paths in their transcripts go in `tests/programs/pdf/` for object comparison alone.

```sh
python3 scripts/compare_tex_engine.py --record-pdf \
    crates/tex-engine/tests/programs/pdf_mag.tex \
    crates/tex-engine/tests/programs/pdf_objects.tex \
    crates/tex-engine/tests/programs/pdf_threads.tex \
    crates/tex-engine/tests/programs/pdf_missing_threads.tex \
    crates/tex-engine/tests/programs/pdf_snap.tex \
    crates/tex-engine/tests/programs/pdf/pdf_font.tex \
    crates/tex-engine/tests/programs/pdf/pdf_spaces.tex
cargo test -p tex-engine --test programs
```

## Missing, in order of priority

1. Space insertion for glyphs inside a virtual font packet needs a separate
   check. The present implementation uses the text run before virtual font expansion.
2. Not looked at yet: `\pdfcolorstack` page modes, `\pdfrefximage` and `\pdfannot` in
   leaders, `\pdfmatch` flags, `\pdfescape*`, `\pdfgentounicode` with ligatures,
   `\pdfomitinfodict`, `\pdfinfoomitdate`, `\pdfmajorversion`, compression of imported objects,
   `\pdfpxdimen`, `\letterspacefont`, `\pdfcopyfont`, autoexpand, `\pdfadjustinterwordglue`,
   `\pdfprependkern`, `\knbscode` etc., `\pdfuniqueresname`, `\pdfxformname`, `\pdfximagebbox`,
   `\pdfpagesattr`, `\pdfpkmode`. Transcript programs for some of them exist already
   (`ls crates/tex-engine/tests/programs`); the PDF side was never compared.
3. Small known differences, see "Open differences found on the way".

## Design decisions

* **Same object structure as pdfTeX instead of a loose comparison.** The statistics block prints
  the number of objects, and only equal structure lets a program compare everything
  automatically. Cost: a few more small objects per file.
* **Slanted and extended fonts stay a text matrix.** pdfTeX writes a second font named
  `...-Slant_167` with another FontMatrix. The engine draws with `Tm` and shares one subset for
  all variants: same picture, smaller file. The object count therefore differs by the duplicates.
* **Gamma belongs to the image, taken when it is first shipped** (`Image::gamma`), because pdfTeX
  reads the three parameters then and not at `\pdfximage`. It is part of the page digest
  (`pdf/identity.rs`) and of `Object` equality, so the tail comparison sees it without more code.
* **Glyph widths rounded to 0.1 are used for positions too**, because the rounded width is what a
  viewer adds up; otherwise long strings drift by up to 0.05/1000 em per glyph.
* **Included PDF files keep their own fonts.** pdfTeX replaces embedded Type 1 fonts that its map
  knows by its own font objects. Not imitated: it needs the map and the font while including and
  changes nothing visible.
* Font maps belong to a job. Engine snapshots share the map until the next change.
  Tail reuse checks the map, fixed entries and encodings already reported. Page
  identities include effective overrides in sorted order. The DVI driver still
  handles its own map changes when it writes PDF.
* A logical timer belongs to the snapshot. An edit can change its value and
  still reuse a tail with no timer reads or resets. A host timer makes all
  snapshots after its first use ineligible for reuse on the next pass.

## Facts from black-box probes

Installed: pdfTeX 3.141592653-2.6-1.40.25 (TeX Live 2023/Debian), run as
`SOURCE_DATE_EPOCH=1000000000 FORCE_SOURCE_DATE=1 pdftex -ini -etex -translate-file=cp227.tcx
-interaction=nonstopmode FILE`. Every probe started with `\catcode`\{=1 \catcode`\}=2
\pdfoutput=1 \font\r=cmr10 \r \leavevmode` and similar settings.

### `\mag`

Probe: page with text, rule, image, link, destination, form, `\mag=2000`.
* Contents start with `2 0 0 2 0 0 cm` (mag/1000) if mag is not 1000. All other numbers of the
  contents are the unmagnified ones.
* MediaBox, `/Rect` and destination coordinates are multiplied by mag: first round(sp*mag/1000),
  then conversion to bp. This includes `\pdfpagewidth`, `\pdfpageheight` and computed page sizes.
* Not affected: zoom of destinations, contents and `/BBox` of forms, `\the\pdfhorigin`,
  `\the\pdfpagewidth`, `\pdflastxpos`, `\pdflastypos`, natural image sizes, PK resolution.

### threads

* `\pdfthread` makes one bead. Its rectangle works like that of annotations with
  `\pdfthreadmargin`; running dimensions come from the enclosing box. Allowed in hlists and vlists.
* `\pdfstartthread`/`\pdfendthread` only in vlists. Errors: `pdfTeX error (ext4): \pdfstartthread
  ended up in hlist.`, `\pdfendthread ended up in hlist.`, `\pdfendthread ended up in different
  nesting level than \pdfstartthread.`; in a form: `threads cannot be inside an XForm`.
* `\pdfendthread` without a start says nothing; a second start replaces the first one.
* A running thread goes on in the following vlists of the same nesting level **on the same page
  only**, and only when the depth was omitted. At `\pdfendthread` with running depth,
  bottom = cur_v + margin. The thread margin is applied after the matrix transformation.
* File: catalog `/Threads [...]` in reverse order of creation (at the first bead, or at a thread
  action when the annotations of its page are written). Thread: `<< /F first-bead /I << /Title
  (name) >> >>` (the number as title for `num`); with `attr`, the text stands instead of `/I`, the
  last bead with attr wins. Bead: `<< /T thread /V previous /N next /P page /R object >>`, circular,
  `/T` only in the first bead, `/R` a separate array object. Page: `/B [beads]`.
* Actions: `/D n 0 R` for a number in this file, `/D (name)` for names; other file:
  `/F (x.pdf) /D 4` or `/D (name)`.
* Missing thread: `pdfTeX warning (thread): destination num99 has been referenced but does not
  exist, replaced by a fixed one`. The new thread has one bead on page 1 with an inline `/R`
  covering the MediaBox. This bead is absent from the page's `/B`.
  The font file list is printed *before* the thread warnings.

### snapping

* `\pdfsnaprefpoint` stores the current position; it is kept over pages; default y = 0, the top of
  the page.
* `\pdfsnapy g`, w = natural width: `last = ref + w*trunc((cur_v-ref)/w)`, `next = last + w`,
  `up = cur_v-last`, `down = next-cur_v` (up may be negative). Up is allowed if up < shrink, down if
  down < stretch (strict; an infinite order always allows). Take up if it is allowed and (down is
  not allowed or up < down), else down if allowed, else nothing. cur_v moves.
* Natural width 0pt makes pdfTeX crash (SIGFPE): the engine should just not snap.
* Negative natural width: `pdfTeX error (ext1): negative snap glue.` The error
  occurs while scanning the node. Negative stretch and shrink are accepted.
* In a horizontal box the reference point is set but the grid and compensation
  nodes have no effect on the position.
* `\pdfsnapycomp r` looks ahead in the same vlist to the next `\pdfsnapy`, computes the shift that
  it would make (distances with the glue as set; later comps are not considered) and moves cur_v by
  r/1000 of it. `\pdfsavepos` confirms that ties round away from zero, in either
  direction. The position of the next grid includes earlier compensations.

### spaces

* `\pdfinterwordspaceon/off` switch at shipping; the state is kept over pages.
* A character 32 is written directly after the previous glyph if the text array is still open, font
  and baseline are the same, and `round(gap*1000/size)*size > (space - space_shrink)*1000` with the
  current `\fontdimen` 2 and 4 (for real fonts behind virtual fonts: the values of the TFM file).
* If the real font has an encoding file with `/space` at 32 and is not expanded, its own character
  32 is appended: `(a )-18806(b)`. Otherwise the space font: `/F2 9.9626 Tf( )Tj/F1 ... Tf x y Td`.
* Space font: `pdftexspace`, or the last `\pdfspacefont{name}` before the first use; loaded once at
  its design size as an engine font, so it takes the next font number. If missing:
  `! Font \csname\endcsname=NAME not loadable: Metric (TFM) file not found.`
* `\pdffakespace` sets character 32 of the space font at the current place, whether on or off.

### clock

`\pdfelapsedtime` counts 1/65536 s since the start or `\pdfresettimer`.
The reference checks in `pdf_clock.tex` do not assume a particular processor speed.

### primitives

* The engine registers 325 TeX primitives and parameters plus 228 extensions
  for pdfTeX. Of these, 552 have the same `\ifdefined` and `\meaning` in the
  engine and both installed programs. The recorded transcript comes from
  pdfTeX 1.40.25 (TeX Live 2023) and also matches 1.40.28 (TeX Live 2025).
* Separate probes found two differences between these releases. Both
  `\pdfptexuseunderscore` and `\ignoreprimitiveerror` are undefined in 1.40.25
  and defined in 1.40.28. The engine registers only `\pdfptexuseunderscore`.
  The common transcript excludes both. The registration test checks these
  two choices independently.

### transcript

* `{.../pdftex.map}` is printed at the first need: first glyph shipped, `\pdffontname`,
  `\pdffontobjnum`, or the first `\pdfmapfile`/`\pdfmapline` item with `+`, `=` or `-` (also
  `\pdfmapfile{+}`), or an included PDF page with fonts (`<./p1.pdf{pdftex.map}>`). If the first
  item has no prefix, the default map is never read. Pages with rules only name no map.
* The map is **not** part of a format: after `\pdfmapfile{one.map}\pdfmapline{+foo ...}\dump`, a
  run with this format reads pdftex.map at the first glyph, and `+foo` gives no warning.
* Items are processed at once; each file prints `{path`, warnings, `}`; `.map` is added.
  Warnings: `pdfTeX warning: pdftex (file one.map): fontmap entry for `cmr10' already exists,
  duplicates ignored` (without `(file ...)` for `\pdfmapline`); `(file foo.map): cannot open font
  map file`; `invalid entry for `cmss12': ExtendFont value too big: 3.5` and `SlantFont value too
  big: 2.5`; `=`/`-` on an entry of a shipped font: `has been used, replace/delete not allowed`.
  No prefix acts like `+`; `=` replaces silently; `-` of an unknown name is silent;
  `\pdfsuppresswarningdupmap=1` hides duplicates. An entry is fixed when its font is first used.
* `{.../8r.enc}` once each, at the first shipping of a font that needs it.
* At the end, after the closing parenthesis, font files sorted by base name: `<.../cmr10.pfb>`,
  `<<...>>` for a full font, ` <.../cmtt10.600pk>` for PK. A file used with two slants is named
  twice.
* `\pdfrestore` without `\pdfsave`: `pdfTeX warning: pdftex: \pdfrestore: missing \pdfsave`.
  `\pdffontname` of a virtual font: fatal `pdfTeX error (font): command cannot be used with virtual
  font.`; undefined font: `invalid font identifier.`
* Order at the end (probe `miss.tex`: links to missing names x, y, z, numbers 2, 3, page 7,
  `\pdfpageref9`): pages first, `Page 9 has been referenced but does not exist!` and then 7 (with
  `!`), then missing destinations, **last referenced first** (num2, y, z, num3, x), then the font
  files, then missing threads. The engine prints names before numbers in sorted order, without `!`,
  and does not report page 7 of a `goto page` action.

Statistics block, also after `No pages of output.`:

```
PDF statistics:
 1571 PDF objects out of 1728 (max. 8388607)
 1300 named destinations out of 1440 (max. 500000)
 1 words of extra memory for PDF output out of 10000 (max. 10000000)
```

* With object streams a second line: ` 7 compressed objects within 1 object stream`. One page with
  a rule: 4 of 8 objects at `\pdfobjcompresslevel` 1 and 2, 5 at 3. No such line for minor version 4.
* Tables start at 1000, 1000 and 10000 and grow by a fifth (integer): 1000, 1200, 1440, 1728, 2073,
  2487, 2984, 3580, 4296, ..., 7423; words 10000, 12000, 14400. Exactly 1000 used still shows 1000.
* Words: start 1; `\pdfobj` +4 (also `\immediate`; `reserveobjnum` +0); `\pdfximage` +5;
  `\pdfxform` +6; `\pdfoutline` +8; each bead +5; `\pdfannot`, links, destinations, `\pdfinfo`,
  `\pdfcatalog`, `\pdffontattr` +0; the first assignment to each of `\efcode`, `\lpcode`,
  `\rpcode`, `\knbscode`, `\stbscode`, `\shbscode`, `\knbccode`, `\knaccode` of a font +256 (also
  when the value is 0; reading costs nothing; `\tagcode` +0). `\pdffontexpand ... autoexpand`
  brings the total to 2048 per font, including previously assigned tables, and nothing
  for tables set later. `\pdfcopyfont` and `\letterspacefont` cost nothing at creation.
  Assigning `\lpcode` to a copy costs 256 even when the original already has that table.
* Objects: page with one rule 6; with one glyph 10; second font +4; `\pdfannot` +1; one link 11 in
  all; missing destination +1; first named destination +3 in all; one bead +4, next bead +2.
  `\pdfdraftmode1` with one glyph: 5.

What cannot be equal: object counts when a font is slanted or extended (see above) or when a PDF
with map fonts is included; the byte count of the file (compression, subset of the fonts). Paths
can only be compared as base names.

### Images, gamma and small parameters

* `\pdfomitprocset`: < 0 always writes `/ProcSet`, 0 omits it for PDF 2.0, > 0 omits it.
* `\pdfsuppressptexinfo` bits: 1 `/PTEX.Fullbanner`, 2 `/PTEX.FileName`, 4 `/PTEX.PageNumber`, 8
  `/PTEX.InfoDict`; -1 all.
* Gamma (probe: 256 shades with and without `gAMA`, `sRGB`, `tRNS`, palettes, 1, 2, 16 bits; five
  settings of the parameters). Defaults 1000, 2200, 0. Nothing happens unless
  `\pdfimageapplygamma` is not 0 *when the image is first shipped* (an image made under 1 and
  another made under 0 on one page shipped under 1 are both corrected). Exponent = 1/(file gamma *
  `\pdfgamma`/1000); file gamma from `gAMA`, 1/2.2 for `sRGB`, else 1000/`\pdfimagegamma`. No
  correction if the product is within 0.05 of 1. Palettes are corrected in the palette, the mask
  and 1-bit images never. E.g. product 2.2: 21, 42, 126, 210, 252 become 82, 112, 185, 233, 254.
  With any `\pdfimageapplygamma`, the ` (PNG copy)` in the transcript disappears.
* `\pdfpkresolution=0` means 72 dpi; the engine takes 600 (not fixed).

## Open differences found on the way

* Type 3 fonts from PK files (probe `\pdfmapfile{none.map}` with cmtt10): right on the page, but
  built differently. pdfTeX: `/FontMatrix [0.01204 0 0 0.01204 0 0]` (72/dpi/size), all numbers in
  pixels, `/Widths [43.6 0 ... ]`, `/Name /F2`, widths, encoding (`/.notdef` in gaps) and
  `/CharProcs` as objects, glyph `43.6 0 4 0 40 36 d1\nq\n35 0 0 36 4 0 cm\nBI\n/W 35\n/H 36\n/IM
  true\n/BPC 1\n/D [1 0]\nID ...\nEI\nQ`.
* `/F` numbers of fonts behind virtual fonts: pdfTeX numbers them when they are loaded (F9), the
  engine after all engine fonts (F13).
* Images of 2 or 4 bits with gamma correction are written with 8 bits per sample, 16-bit samples
  may differ by 1.
* Included PDF pages (`tests/programs/pdf_images.tex` with `--pdf --objects`; pictures and
  transcript are equal, objects are not):
  * a page and the included forms on it refer to one `/Group` object, also on the next page that
    uses the same form; the engine writes the group once for the page and again inside each form;
  * pdfTeX leaves out resources that are no dictionaries (`/Foo 7`, `/ProcSets [/PDF]`; it warns
    about them as "ignored"), the engine warns too but still copies them;
  * `/BBox` keeps the digits of the file (`100.123456`), the engine rounds to four;
  * the stream is copied as it is, the engine compresses it. pdfdump shows `/Length 12` for these
    forms of pdfTeX although it should hide lengths; the cause was not looked at.

## Checks

| Check | Result |
| --- | --- |
| `scripts/compare_tex_engine.py --pdf --objects` for `pdf_mag` | pdfTeX 1.40.28, both pages and all compared objects match at `\mag=1250`. Checked explicit and computed page sizes, a form, links, XYZ and FitR destinations, and saved coordinates |
| `scripts/compare_tex_engine.py --pdf --objects` for `pdf_objects`, `pdf/pdf_font` | equal in every object. `pdf_nodes` has no shipped page and tests the transcript only |
| the same for `pdf_images` | without `--objects` equal; with it 90 lines differ, see above |
| 9 kinds of PNG files, 1 to 16 bits | every object equal |
| Gamma: 20 PNG files with default parameters and with `\pdfgamma=2200` | samples equal except 2-bit and 16-bit images, see above |
