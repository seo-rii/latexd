# `\special` and pictures in the XeTeX profile

State, open work, decisions and measured rules.

Reference programs: xetex 0.999995 (TeX Live 2023/Debian), xdvipdfmx 20220710.

## 1. What is done

`Config::program == Program::XeTex` now writes PDF from the page model and executes `\special`
when a page is shipped. Code: `crates/tex-engine/src/special/`.

| File | Contents |
| --- | --- |
| `mod.rs` | `SpecialState`, page begin/end, dispatch of `pdf:`, `x:`, `dvipdfmx:`, `color`, ... |
| `value.rs` | `Value`, `Dict`, `Reader`: PDF objects, numbers, lengths, `@name` |
| `color.rs` | colour stack, `pdf:bc/sc/ec`, dvips names, background, colour spaces |
| `transform.rs` | `Placement`: width, height, depth, scale, rotate, matrix, bbox, clip, page |
| `objects.rs` | `@name`, obj, put, close, stream, fstream, names, docinfo, docview, resources |
| `annotations.rs` | ann, bann/eann, dest, out, article, bead |
| `figures.rs` | image, bxobj/exobj/uxobj |
| `pictures.rs` | XeTeX picture commands, transformations, PDF page counts and XDV output under the optional `opentype` feature |
| `tests.rs` | 10 documents run through the engine |

Commands that work:

- `pdf:` literal (also `direct`), code, content, bcontent/econtent, btrans/etrans, bcolor,
  setcolor, ecolor, bgcolor, ann, bann/eann, nolink/link, dest, out, article, bead/thread, obj,
  put, close, stream, fstream, docinfo, docview, names, pageresources, bxobj/exobj/uxobj,
  image/epdf, mapline, mapfile, trailerid, minorversion, majorversion, bop, eop, and all their
  long and short names. `tounicode` and `xann` are accepted without effect. `encrypt` is
  reported as unsupported.
- `x:` gsave, grestore, scale, rotate, backgroundcolor, renderingmode, fontmapline, fontmapfile.
  `textcolor`, `outline`, `shadow` (and `...off`), `initoverlay`, `clipoverlay` give a warning,
  as in xdvipdfmx.
- `color push/pop/SPEC` with rgb, cmyk, gray, hsb, spot and the 68 dvips names, `background`,
  `papersize=`, `landscape`, `dvipdfmx:config g LENGTH`.
- References `@name @thispage @prevpage @nextpage @pageN @resources @catalog @pages @names
  @docinfo @xpos @ypos`.

Links to a named destination become the same `Spec::Link` with `Action::Goto` as those of pdfTeX,
and standard views become `PlacedDest`, so single-page files, page digests and the viewer need
no change. Characters keep their source positions; pictures get the position of the `\special`.

Interfaces that others can build on:

- `Config::xdv`: write XDV instead of PDF in the XeTeX profile (`\pdfoutput` does not count there).
  `Config::dvipdfmx`: execute `\special` with the primitives and formats of pdfTeX, as for DVI output
  with xdvipdfmx after it. `Engine::follows_dvipdfmx()` is true for both.
- `PdfState::special: SpecialState`, `Engine::execute_special(&[u8], origin: u32)`.
- `Engine::picture_object(path, page, page_box, Dict) -> object`, `Engine::place_picture(object,
  &Placement)`, `special::figures::natural_size(&ImageInfo)`. The XeTeX commands and explicit
  `pdf:image` specials use these same functions.
- `Object::Part(FilePart)`, `Outline::level: Option<i32>`, `Form::{origin, placed_by_origin}`,
  `Page::{more_fonts, more_objects, resources_object}`, `Page::shift`, `DestKind::Object(i32)`,
  `OutputParams::follow_references`.
- `texrun --program pdftex|xetex|dvipdfmx --xdv`; `compare_tex_engine.py --program xetex|dvipdfmx`,
  `--runs N`, `--with-file FILE`.

## 2. What is missing, most important first

1. **Driver errors for out-of-range pages.** XeTeX writes the requested page number to XDV,
   even when the page it measured has a different number. For `page -1` the direct PDF path
   selects the last page. The reference driver can fail on this input. See section 5.6.
2. **`pdf:pagesize`** is reported as unknown. Semantics in 5.5; `set_page_size` is there.
3. **Sessions are not tested with specials.** `special` is in `same_fields!` of `tail.rs` as a
   whole, and objects that a later page changes are refused by the existing check in `compare`.
   A test like `an_edited_document_equals_a_clean_run` with a XeTeX document that has open
   colours, a link over two pages, named objects and `pdf:put` is missing. `OpenArea` holds no
   index into `specs`, so it needs no renumbering; `Capture.page` exists only while a page is
   shipped.
4. **tpic, `ps:`/`ps::`/`" `, `psfile=`, `html:`**: nothing is written; they give the warning
   "this command is not known". Probes in 5.2 to 5.4. `header=` and `!` should be ignored
   without a warning: latex + l3backend-dvips writes `header=l3backend-dvips.pro`.
5. **Daemon and browser**: the page model is the shared one, but neither
   `crates/latexd` nor `crates/tex-engine-wasi` was run with `Program::XeTex`.
6. **Font map lines**: `pdf:mapline` goes through the parser for `pdftex.map` lines. The format
   of dvipdfmx (`tfm encoding file -s slant -e extend`) is only read right where both agree.
   `pdf:mapline cmr7 default cmtt10.pfb` works in xdvipdfmx, here it is read as the PostScript
   name `default`, and `cmtt10.pfb` without `<` is dropped.
7. **Transparency groups**: `Page::group` stays empty in the profile, because `write_used` is
   not called. What xdvipdfmx does with the `/Group` of an included page was not probed.
8. **Not exercised by any run**: `\mag` other than 1000 in PDF pages, `pdf:article/bead`, `pdf:bgcolor`, colour spaces in `pdf:bc @cs`, bop/eop, a form that is used
   before its definition together with `width`/`height` (the size is ignored there), `pdf:put` on
   an annotation. The code follows section 5.1, but has no test.
9. **`dvipdfmx:config` is executed where it stands**, for links that end later. xdvipdfmx uses the
   one of page 1 for the whole file (5.1). hyperref writes it on page 1, so its documents differ
   only for links before it. Options other than `g` are ignored.
10. **Speed** was not measured. In the 8-bit engine two tests of `special.link.is_some()` were
    added at the begin and end of each box, only while a PDF page is shipped.
11. Text from the engine must be UTF-8: `convert_texts` turns `/Title`, `/Author`, `/Subject`,
    `/Keywords`, `/Contents`, `/T`, ... into UTF-16. `token_bytes` must give UTF-8 once
    characters are code points.

## 3. Design decisions

- **A `base` point instead of a second coordinate system.** xdvipdfmx shifts each page by
  `1 0 0 1 72 (H-72) cm` and all code is relative to that. Here `base` is 1 inch from the upper
  left corner: `pdf:code` is a `Literal{SetOrigin}` at `base`, `pdf:literal` one at the current
  point, `q` is `Save` at `base`. So no new `PageOp` was needed, and unbalanced `q`/`Q` in code
  (pgf) keeps its meaning.
- **Objects are text.** `Object::Raw` holds the serialised object; `pdf:put` reads, merges and
  writes it again. So tail comparison, digests and output work as for `\pdfobj`.
- **Only referenced objects are written** (`follow_references`): the writer follows `N 0 R` in
  everything that it writes. pdfTeX needs `\pdfrefobj` and stays as it was.
- **Links are computed lazily.** `OpenArea` remembers how far the page was read; the rectangle is
  made at the end of a box on the level of the start, so characters cost nothing. Before each
  change of the matrix the area so far is transformed (`collect_link_area`).
- **Bookmarks** are `Object::Outline` with `level`; empty entries for skipped levels are made
  when the file is written.
- **Problems are warnings** `xdvipdfmx:warning: \special{...}: reason` in the transcript. The
  page is always shipped, also where xdvipdfmx ends with a fatal error (missing picture).
- Known deviations from xdvipdfmx, on purpose:
  - `@xpos/@ypos` and annotations inside `bcontent` and forms are true page positions;
    xdvipdfmx adds the shift twice or gives form coordinates.
  - Destinations keep their names, also unused ones. xdvipdfmx renames them to `(0)`, `(1)` and
    drops unused ones unless `-C 0x10` is given.
  - Rounding: positions have 4 decimals (xdvipdfmx 3), object numbers and `/F1`, `/Im1` differ.

## 4. Checks

`scripts/compare_tex_engine.py --program dvipdfmx --pdf --resolution 100` finds no difference in `tests/specials`:
`colors.tex`, `links.tex`, `pictures.tex` (plain TeX) and, with a LaTeX format, `lcolor.tex`,
`lhyper.tex`, `ltikz.tex`. The comparison uses 8-bit fonts and the dvipdfmx drivers of the packages.
XeLaTeX itself with its drivers was not compared.

"Same" for `--program dvipdfmx` means: equal page pictures (at most 0.5 % of the dark pixels
differ by more than 64), page sizes, link rectangles (one decimal), destinations, outline,
catalog entries and document information, and equal transcripts apart from driver messages.

How to repeat the comparison:

```
cargo build --release -p tex-engine --example texrun
cd crates/tex-engine/tests/specials
python3 ../../../../scripts/compare_tex_engine.py --program dvipdfmx --pdf --resolution 100 \
  --with-file s.png --with-file s144.png --with-file box.pdf colors.tex links.tex pictures.tex
# LaTeX documents need a format that texrun has made, DIR/pdflatex.fmt:
python3 ../../../../scripts/compare_tex_engine.py --program dvipdfmx --pdf --resolution 100 --format pdflatex \
  --formats DIR --runs 2 --with-file s.png --with-file box.pdf lcolor.tex lhyper.tex ltikz.tex
```

The LaTeX documents start with `\pdfoutput=0`, because the pdfTeX format sets 1 and the engine
has no option `-output-format`. `lhyper.tex` also sets `\pdfpagewidth=0pt`: a format of pdfTeX
sets A4, and the profile applies a nonzero value to each page, as XeTeX does. In the real XeTeX
profile both lines and the option `dvipdfmx` of the packages can go. The script needs `pypdf`, poppler and mutool.

## 5. Facts from black-box probes

Probes with plain XeTeX need a format that Debian does not ship:
`xetex -ini -etex -jobname xetex '\input xetex.ini'`. Each probe ran
`xetex -no-pdf X.tex; xdvipdfmx -z 0 -C 0x40 X.xdv`. `pre.tex` was: cmr10 as `\r`, page 300 x 200 bp,
`\def\s#1{\special{#1}}`. "->" shows what is in the content stream or file.

### 5.1 General

- Page frame: `q 1 0 0 1 72 (H-72) cm 0 G 0 g ... Q`.
- `pdf:literal 0 0 m` at a point -> `1 0 0 1 x y cm 0 0 m 1 0 0 1 -x -y cm`; `literal direct` and
  `code` -> as they are; `content X` -> `q 1 0 0 1 x y cm X Q`. `pdf:literal page X` writes the word
  "page". `literal reverse` is ignored with a warning. `pdf:direct`, `pdf : code`, `PDF:`, `pdf:page`,
  `pdf:pages`, `pdf:nobreak`, `pdf:break`, `pdf:linkon` are unknown.
- Units: `width 10 height ...` fails (unit required if a word follows); in, cm, mm, pt, bp, pc, dd,
  cc, sp, `true` work; em, ex, px fail. `\mag` 2000 doubles lengths, not `true` ones. `bbox` takes
  plain numbers. After an unknown key the whole command fails.
- `btrans rotate 90 scale 2 1` -> `0 2 -2 0 ... cm` (a second number for scale is left over, warning);
  `xscale 2 rotate 90` -> `0 2 -1 0`; a matrix wins over scale and rotate; `matrix 1 2 3 4 5` fails.
  After every etrans/grestore/econtent the current colour is written again.
- Colours: stack survives page ends; `color rgb ..` without push clears it (warning if nested);
  `color set` and `color push 0` are invalid; values out of 0..1 or a wrong count push nothing; 3
  decimals; `pdf:bcolor [0 1 0] [0 0 1]` = fill green, stroke blue; `bc fill [..]`, `bc stroke [..]`;
  `bc @cs [t]` -> `/XC0 CS t SCN /XC0 cs t scn`; `color push spot foo 0.3` -> `/foo CS 0.3 SC /foo cs
  0.3 sc`; `black` is unknown, `Red` is cmyk 0 1 1 0.
- `background gray .9` -> stream before the page `q 0.9 g ... 0 0 W H re f Q`; `gray 1` -> nothing.
- `x:renderingmode 2 0.3` -> `2 Tr 0.3`, `x:renderingmode 1 2 0 0 1 RG` -> `1 Tr 2 0 0 1 RG`: what follows the
  mode is code. `initoverlay 1` + `clipoverlay 1 2` -> `Q` and `q` around the text.
- Links: only characters and pictures count for the rectangle, not rules, glue or kerns. Level =
  nesting of boxes at `bann`; each box on that level gives an own annotation, also on later pages.
  `dvipdfmx:config g 3bp` grows link rectangles by 3bp on all sides, but not those of `pdf:ann`: in
  probe l1 `ann width 10bp height 5bp depth 1bp` in `btrans scale 2 rotate 90` gave
  `[67.258 118 79.258 138]`, which is 12 x 20, and a link around "a" `[77.579 115 88.56 125.289]`.
  The driver reads `config` on page 1 only, before it draws, and uses it for the whole file: with
  `config g 3bp` between two links of page 1 both grew, and the one on page 2, too; the first `config`
  on page 2 changed nothing; `g 9bp` on page 3 after `g 3bp` on page 1 left 3bp.
- `pdf:dest (a) [@thispage /XYZ @xpos @ypos null]` after a transformation gives the transformed point
  (`/XYZ 77.26 118 null`). A second definition of a name is ignored with a warning.
- Outline probe k2: levels -1, 0, 1, 2 work as depth; `out 3` directly after `out 1` makes an entry
  `<No Title>` with `/C[1 0 0]/F 1` and a JavaScript action (the engine writes no action); a first entry
  with level 3 and a later one with level 1 are siblings; `[]` open, `[-]` closed, `[1]`, `[1 ]`, `[ ]`
  fail; `/Count` of closed entries is negative; root `/Count` = number of top entries.
- Articles (l2): `/Threads` in the catalog; thread `<</F first /I info>>`; bead `/T` only in the first,
  `/P /R /N /V` as a ring; page `/B`. An article without beads is not in `/Threads`.
- Objects (c1): `put @arr 3 (x)` appends all values, `put @dict` replaces keys at the top level;
  a second `obj` with the same name is ignored; `put` after `close` fails, references still work;
  undefined references are `null`. `docinfo` later values win, **empty strings are dropped**.
  `docview` merges `/ViewerPreferences` entry by entry.
- `pageresources`, `bop`, `eop` hold for all later pages, too (k1): `/Contents[bop page eop]`,
  outside of the shifted system.
- `image @im hide (s.png)` + `put @resources <</XObject <</foo @im>>>>` works (used by pgf).
- Reused UTF-8 text: `/Title (é)` -> UTF-16BE with BOM in docinfo, outlines and annotations; D, URI,
  NM and unknown keys keep the bytes.
- `mapline cmr7 default cmtt10.pfb`, `mapline cmr8 CMSL10 <cmsl10.pfb` and
  `x:fontmapline cmsl12 default cmtt10.pfb` replace; `mapline +cmr9 ...`, `-cmr5`, `= cmr12 cmti12` did not change
  anything for fonts that are in the map already.
- Fatal in xdvipdfmx (exit 1, "No output PDF file written."): a missing picture
  (`Image inclusion failed. Could not find file`), and `put @resources` into a category whose value is
  an object (`typecheck: Invalid object type`). `obj @x /Na#20me` and `bc @cs [0.5]` with a `/Separation`
  that has its function inside the array both work.

Pictures, s.png has 40 x 20 pixels, box.pdf is in `tests/specials` (crop box 10 10 90 50):

| options | s.png, `a b c d e f cm` |
| --- | --- |
| none | `40 0 0 20 0 0` |
| `width 100bp` | `100 0 0 50 0 0` |
| `depth 10bp` | `20 0 0 10 0 -10` |
| `height 30bp depth 10bp` | `80 0 0 40 0 -10` |
| `width 100bp depth 10bp` | `100 0 0 10 0 -10` |
| `width 100bp height 30bp depth 10bp` | `100 0 0 40 0 -10` |
| `width 100bp scale 2` | `200 0 0 100 0 0` |
| `xscale 2 rotate 90` | `0 80 -20 0 0 0` |
| `bbox 10 5 30 20` | `20 0 0 15 -5 -3.75`, clip `.25 .25 .5 .75 re` |
| `bbox 10 5 30 20 width 100bp` | `200 0 0 100 -50 -25` |
| `bbox 10 5 30 20 width 100bp height 100bp` | `200 0 0 133.333 -50 -33.333` |

| options | box.pdf (form with the box as `/BBox`, matrix identity) |
| --- | --- |
| none, `page 2`, any `pagebox` | no matrix: point (0,0) of the page is at the current point |
| `width 100bp` | `1.25 0 0 1.25 0 0` (relative to the width of the box) |
| `bbox 10 5 30 20 width 100bp` | `5 0 0 5 -50 -25`, clip `10 5 20 15 re` |
| `matrix 2 0 0 2 5 5 width 10bp` | `.2 0 0 .2 5 5` |

Page 2 has `/Rotate 90` and media box 10 20 110 80: form matrix `0 -1 1 0 -10 130`.
Forms: `uxobj @f` with `width/height/depth` for a form of 20 x (8+2): `width 40bp` -> 2 2;
`height 16bp` -> 1.6 1.6; `height 16bp depth 4bp` -> 2 2 and 4 down; `depth 4bp` -> .4 .4 and 4 down;
`scale 2 depth 4bp` -> `.8 0 0 .8` and 8 down. The engine follows this table.

### 5.2 tpic (not implemented)

Raw probe: units are milli-inches, 1 = 0.072bp, y points down.
```
A\s{pn 10}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{fp}B\par
C\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{ip}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{da 0.05}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{dt 0.05}\par
\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{pa 0 500}\s{sp}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{pa 0 500}\s{sp 0.1}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{pa 0 500}\s{sp -0.1}\par
\s{ar 100 200 300 400 0 3.14159}\s{ar 100 200 300 400 0 6.29}\s{ia 100 200 300 400 1 2}\par
\s{sh}\s{pa 0 0}\s{pa 500 0}\s{pa 500 500}\s{pa 0 0}\s{fp}\s{sh 0.2}\s{ar 100 200 300 400 0 6.29}\s{wh}\s{pa 0 0}\s{pa 500 0}\s{pa 0 0}\s{fp}\s{bk}\s{pa 0 0}\s{pa 500 0}\s{pa 0 0}\s{ip}\s{sh 0.7}\s{ia 100 200 300 400 1 2}
\bye
```

Result:

```
stream q 1 0 0 1 72 128 cm 0 G 0 g
     BT /F0 9.9626 Tf 0 -10 Td[(A)]TJ ET
     q 1 0 0 -1 7.472 -10 cm 1 j 1.4 M .72 w 0 0 m 0 0 l 36 0 l 36 36 l S Q
     BT /F0 9.9626 Tf 7.472 -10 Td[(B)]TJ -7.472 -20 Td[(C)]TJ ET
     q 1 0 0 -1 7.195 -30 cm 1 j 1.4 M .72 w [ 3.6] 0 d 0 0 m 0 0 l 36 0 l 36 36 l S Q
     q 1 0 0 -1 7.195 -30 cm 1 j 1.4 M .72 w [ .72 3.6] 0 d 1 J 0 0 m 0 0 l 36 0 l 36 36 l S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w 0 0 m 18 0 l 30 0 36 6 36 18 c 36 30 30 36 18 36 c 0 36 l S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w [ 7.2] 0 d 0 0 m 18 0 l 30 0 36 6 36 18 c 36 30 30 36 18 36 c 0 36 l S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w [ .72 7.2] 0 d 1 J 0 0 m 18 0 l 30 0 36 6 36 18 c 36 30 30 36 18 36 c 0 36 l S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w n 28.8 14.4 m 28.8 30.306 19.129 43.2 7.2 43.2 c -4.729 43.2 -14.4 30.306 -14.4 14.4 c S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w n 28.8 14.4 m 28.8 26.891 22.761 37.959 13.847 41.803 c 4.933 45.646 -4.823 41.39 -10.309 31.265 c -15.795 21.139 -15.76 7.452 -10.223 -2.623 c -4.685 -12.699 5.093 -16.866 13.987 -12.942 c 22.881 -9.017 28.863 2.105 28.799 14.596 c S Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w 0.5 g 0 0 m 0 0 l 36 0 l 36 36 l 0 0 l b Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w 0.8 g n 28.8 14.4 m 28.8 26.891 22.761 37.959 13.847 41.803 c 4.933 45.646 -4.823 41.39 -10.309 31.265 c -15.795 21.139 -15.76 7.452 -10.223 -2.623 c -4.685 -12.699 5.093 -16.866 13.987 -12.942 c 22.881 -9.017 28.863 2.105 28.799 14.596 c b Q
     q 1 0 0 -1 0 -30 cm 1 j 1.4 M .72 w 1 g 0 0 m 0 0 l 36 0 l 0 0 l b Q
     q 1 0 0 -1 0 -30 cm 0 g 0 0 m 0 0 l 36 0 l 0 0 l f Q Q
```

`tx` is not supported. `sp` without a number is a solid spline, `sp 0.1` dashed, `sp -0.1` dotted.

### 5.3 PostScript (not implemented)

```
A\s{ps: 1 0 0 setrgbcolor}B\s{ps:gsave 0 0 moveto 10 10 lineto stroke grestore}C\s{" 0 0 moveto 10 10 lineto stroke}D\s{ps::1 0 1 setrgbcolor}E\s{ps:gsave currentpoint translate 2 2 scale 0 0 5 5 rectfill}F\s{ps: grestore}G
\s{ps:gsave currentpoint currentpoint translate 30 rotate neg exch neg exch translate}H\s{ps:currentpoint grestore moveto}I
\s{ps: /DeviceCMYK setcolorspace 1 0 0 0 setcolor}
\s{ps: gsave newpath 0 0 5 0 360 arc closepath 0.5 setgray fill grestore}
\s{ps: 1 setlinejoin 2 setlinewidth [3 1] 0 setdash 1 setlinecap 4 setmiterlimit}
\s{ps: gsave 1 0 0 1 5 5 concat /x 5 def x 0 rmoveto stroke grestore}\s{ps: currentpoint 72 72.27 div dup scale}
\s{ps: 1 setdvipos}\s{ps: SDict begin H.S end}\s{ps: SDict begin [ /Title (x) /DOCINFO pdfmark end}\s{ps::[global] /foo {1} def}
\s{ps: 3 4 add 2 mul 0 moveto 1 2 3 4 5 6 curveto closepath clip newpath}\s{ps: showpage}
\bye
```

Result:

```
stream q 1 0 0 1 72 128 cm 0 G 0 g
     BT /F0 9.9626 Tf 0 -10 Td[(A)]TJ ET 1 0 0 RG 1 0 0 rg
     BT /F0 9.9626 Tf 7.472 -10 Td[(B)]TJ ET
     q 0 0 m 10 10 l S Q
     BT /F0 9.9626 Tf 14.529 -10 Td[(C)]TJ ET
     q 1 0 0 1 21.724 -10 cm 0 0 m 10 10 l S 1 0 0 1 -21.724 10 cm Q
     BT /F0 9.9626 Tf 21.724 -10 Td[(D)]TJ ET 1 0 1 RG 1 0 1 rg
     BT /F0 9.9626 Tf 29.335 -10 Td[(E)]TJ ET
     q 1 0 0 1 36.115 -10 cm 2 0 0 2 0 0 cm Q
     BT /F0 9.9626 Tf 36.115 -10 Td[(F)]TJ ET Q
     BT /F0 9.9626 Tf 42.618 -10 Td[(G)]TJ ET
     q 1 0 0 1 53.757 -10 cm .86603 -.5 .5 .86603 0 0 cm 1 0 0 1 -53.757 10 cm
     BT /F0 9.9626 Tf 53.757 -10 Td[(H)]TJ ET Q
     BT /F0 9.9626 Tf 61.229 -10 Td[(I)]TJ ET
     q n 0.5 G 0.5 g 5 0 m 5 2.761 2.761 5 0 5 c -2.761 5 -5 2.761 -5 0 c -5 -2.761 -2.761 -5 0 -5 c 2.761 -5 5 -2.761 5 0 c h f Q 1 j 2 w [ 3 1] 0 d 1 J 4 M
     q Q 14 0 m 1 2 3 4 5 6 c h W n
```

Not understood ("Interpreting PS code failed"): rectfill, dup, setcolorspace, setdvipos, SDict, `/DOCINFO pdfmark`.
`psfile=` with EPS needs Ghostscript (`D` in dvipdfmx.cfg).

### 5.4 html: (not implemented)

```
\s{html:<base href="http://base/">}A\s{html:<a href="http://x/y">}link\s{html:</a>}B\s{html:<a name="here">}T\s{html:</a>}\s{html:<a href="\string#here">}L\s{html:</a>}\par
\s{html:<a name="x y" href="rel.html">}both\s{html:</a>}\s{html:<A HREF='q'>}up\s{html:</A>}\par\s{html:<img src="s.png">}Z\s{html:<img src="s.png" width="30" height="20">}\par
\s{html:<font color="red">}q\s{html:</font>}\s{html:<b>}
```

Result:

```
5 : <</Type/Annot/Subtype/Link/C[0 0 1]/A<</Type/Action/S/URI/URI(http://base/http://x/y)>>/Rect[79.472
6 : <</Type/Annot/Subtype/Link/C[0 0 1]/A<</Type/Action/S/URI/URI(http://base/#here)>>/Rect[110.052
7 : <</Type/Annot/Subtype/Link/C[0 0 1]/A<</Type/Action/S/URI/URI(http://base/q)>>/Rect[92.202
     BT /F0 9.9626 Tf 38.052 -10 Td[(L)]TJ ET
     q 40 0 0 20 0 -31.937 cm /Im0 Do Q /DPX_GS1 gs
     q 30 0 0 20 6.088 -50 cm /Im0 Do Q /DPX_GS3 gs
```

`<a href>` is a link with `/C[0 0 1]`, URI = base + href; `<a name>` a destination; name and href
together are an error; tags in capitals work; `font`, `b` are ignored.

### 5.5 Page size

- XeTeX writes `pdf:pagesize width Wpt height Hpt` as the first special of each page if
  `\pdfpagewidth` and `\pdfpageheight` are both nonzero.
- `papersize=300bp,200bp` on page 2 of 5: page 1 is A4 (595.28 x 841.89), page 2 and all later
  ones 300 x 200, until the next command. `landscape` swaps.
- `pdf:pagesize width .. height ..`: a missing dimension keeps the old value; `default` gives the
  paper of the command line; `xoffset`, `yoffset` and `depth` had no effect.

### 5.6 `\XeTeXpicfile`, `\XeTeXpdffile` and `\XeTeXpdfpagecount`

The optional `opentype` feature registers these primitives for XeTeX. A sized whatsit
references a `Spec::Picture` containing the path and the special. Shipout writes the special
to XDV or executes it directly with the source position of the picture command. The tests
in `crates/tex-engine/tests/pictures.rs` generate their own PNG, JPEG and two-page PDF.
Run them with `cargo test -p tex-engine --features opentype --test pictures`.

Input, with `\def\i#1{\setbox0\hbox{#1}\message{[\the\wd0, \the\ht0, \the\dp0]}...}`:

```
\i{\XeTeXpicfile s.png }\i{\XeTeXpicfile "s144.png" }\i{\XeTeXpicfile s.png scaled 2000}\i{\XeTeXpicfile s.png xscaled 2000 yscaled 500 }\i{\XeTeXpicfile s.png width 50pt}
\i{\XeTeXpicfile s.png height 50pt}\i{\XeTeXpicfile s.png width 30pt height 50pt}\i{\XeTeXpicfile s.png rotated 90}\i{\XeTeXpicfile s.png rotated 30}
\i{\XeTeXpicfile s.png width 50pt rotated 90}\i{\XeTeXpicfile s.png rotated 90 width 50pt }\i{\XeTeXpicfile s.png rotated 30 width 50pt height 60pt}\i{\XeTeXpicfile s.png rotated 30 height 60pt scaled 500 }\i{\XeTeXpicfile s.png scaled 500 width 60pt scaled 500 }
\i{\XeTeXpdffile box.pdf }\i{\XeTeXpdffile box.pdf page 2 }\i{\XeTeXpdffile box.pdf page 1 crop }\i{\XeTeXpdffile box.pdf page 1 media }\i{\XeTeXpdffile box.pdf page 1 bleed }\i{\XeTeXpdffile box.pdf page 1 trim }\i{\XeTeXpdffile box.pdf page 1 art }
\i{\XeTeXpdffile box.pdf page 1 art scaled 2000 }\i{\XeTeXpdffile box.pdf crop width 30pt rotated 20 }\i{\XeTeXpdffile box.pdf page 3}\i{\XeTeXpdffile box.pdf page -1}\i{\XeTeXpicfile box.pdf}
\message{\the\XeTeXpdfpagecount box.pdf , \the\XeTeXpdfpagecount "s.png" , \the\XeTeXpdfpagecount nonex.pdf  }
\i{\XeTeXpicfile nonex.png }\i{\XeTeXpicfile ia.jpg }
\setbox1\hbox{\XeTeXpicfile s.png }\showbox1
\XeTeXpicfile s.png
\showlists
\bye
```

Box sizes in that order (`rotated`, two requests and so on), depth is always 0:

```
[40.15001pt, 20.075pt, 0.0pt]
[20.07603pt, 10.03801pt, 0.0pt]
[80.3pt, 40.15001pt, 0.0pt]
[80.3pt, 10.0375pt, 0.0pt]
[50.0pt, 25.0pt, 0.0pt]
[100.0pt, 50.0pt, 0.0pt]
[30.0pt, 50.0pt, 0.0pt]
[20.075pt, 40.15001pt, 0.0pt]
[44.80843pt, 37.46046pt, 0.0pt]
[25.0pt, 50.0pt, 0.0pt]
[50.0pt, 100.0pt, 0.0pt]
[50.0pt, 60.0pt, 0.0pt]
[71.76915pt, 60.0pt, 0.0pt]
[60.0pt, 30.0pt, 0.0pt]
[80.3pt, 40.15pt, 0.0pt]
[60.22499pt, 100.375pt, 0.0pt]
[80.3pt, 40.15pt, 0.0pt]
[100.375pt, 60.225pt, 0.0pt]
[90.33751pt, 50.1875pt, 0.0pt]
[60.225pt, 20.075pt, 0.0pt]
[40.15pt, 10.0375pt, 0.0pt]
[80.3pt, 20.075pt, 0.0pt]
[33.32108pt, 24.35599pt, 0.0pt]
[60.22499pt, 100.375pt, 0.0pt]
[60.22499pt, 100.375pt, 0.0pt]
[0.0pt, 0.0pt, 0.0pt]
[0.0pt, 0.0pt, 0.0pt]
[401.5pt, 301.125pt, 0.0pt]
```

Specials in the XDV file:

```
pdf:image matrix 1.0 0.0 0.0 1.0 0.0 0.0 page 0 (./s.png)
pdf:image matrix 1.0 0.0 0.0 1.0 0.0 0.0 page 0 (./s144.png)
pdf:image matrix 2.0 0.0 0.0 2.0 0.0 0.0 page 0 (./s.png)
pdf:image matrix 2.0 0.0 0.0 0.5 0.0 0.0 page 0 (./s.png)
pdf:image matrix 1.24533 0.0 0.0 1.24533 0.0 0.0 page 0 (./s.png)
pdf:image matrix 2.49066 0.0 0.0 2.49066 0.0 0.0 page 0 (./s.png)
pdf:image matrix 0.7472 0.0 0.0 2.49066 0.0 0.0 page 0 (./s.png)
pdf:image matrix 0.0 1.0 -0.99998 0.0 19.92528 0.0 page 0 (./s.png)
pdf:image matrix 0.86603 0.5 -0.49998 0.86603 9.96265 0.0 page 0 (./s.png)
pdf:image matrix 0.0 1.24533 -1.24532 0.0 24.9066 0.0 page 0 (./s.png)
pdf:image matrix 0.0 2.49066 -2.49065 0.0 49.8132 0.0 page 0 (./s.png)
pdf:image matrix 0.96637 0.80084 -0.55792 1.3871 10.95891 0.0 page 0 (./s.png)
pdf:image matrix 1.3871 0.80084 -0.80083 1.3871 15.94023 0.0 page 0 (./s.png)
pdf:image matrix 1.4944 0.0 0.0 1.4944 0.0 0.0 page 0 (./s.png)
pdf:image matrix 1.0 0.0 0.0 1.0 -9.96263 -9.96263 page 0 (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -9.96263 -19.92526 page 2 (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -9.96263 -9.96263 page 1 pagebox cropbox (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 0.0 0.0 page 1 pagebox mediabox (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -4.98131 -4.98131 page 1 pagebox bleedbox (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -19.92526 -19.92526 page 1 pagebox trimbox (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -29.88791 -24.90659 page 1 pagebox artbox (./box.pdf)
pdf:image matrix 2.0 0.0 0.0 2.0 -59.77582 -49.81319 page 1 pagebox artbox (./box.pdf)
pdf:image matrix 0.35107 0.12778 -0.12776 0.35107 1.99252 -3.98505 page 0 pagebox cropbox (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -9.96263 -19.92526 page 3 (./box.pdf)
pdf:image matrix 1.0 0.0 0.0 1.0 -9.96263 -19.92526 page -1 (./box.pdf)
```

- Nodes are shown as `\XeTeXpicfile "./s.png"` and `\XeTeXpdffile "./box.pdf"`.
- `scaled`, `xscaled`, `yscaled`, `rotated` multiply the transformation at once. `width` and `height`
  are requests for the bounding box; they are applied when `rotated` follows or at the end (one of
  them keeps the proportions). A `scaled` after `width` has no visible effect.
- Offsets in the special are multiplied by 72/72.27 (10bp -> 9.96263), numbers have 5 decimals and
  at least one (`1.0`). `page 0` without the option, `page -1` and pages after the end are passed
  on; the size is that of the last page. `pagebox` appears only if a word for the box was given.
- `! Unable to load picture or PDF file 'NAME'.` with the help "The requested image couldn't be read
  because" / "it was not a recognized image format."; the box is empty.
- `\XeTeXpdfpagecount` is 2 for box.pdf and 0 for PNG or missing files.
- The origin and dimensions are stored separately in single precision. Adding them in
  that precision before subtracting the corners explains why the two 40bp sides of the PNG
  and PDF in this example differ by one scaled point. A new rotation acts on the bounding
  rectangle from the previous one. Translations use whole TeX points before conversion to bp.
- In a horizontal list the next DVI move is relative to the position saved before the picture.
  A bare `\shipout\hbox` with three adjacent copies of `s.png` puts their lower left corners
  at (0, -20), (40, -40), (120, -60) bp relative to the standard origin. In a vertical list
  each new movement starts at the preceding picture. The direct PDF path follows both cases.

### 5.7 What the packages write (from their .def files)

- hyperref (hxetex/hdvipdfm): docinfo, docview, dest, bann/eann, put, obj, ann with dimensions,
  close, content BDC/EMC, out with levels, `dvipdfmx:config C 0x0010` and `config g`.
- pgf: bcontent/econtent, code, bcolor/ecolor, `btrans matrix`, bxobj with width/height or bbox,
  `put @resources`, exobj with a dictionary, uxobj, obj, stream, image hide.
- l3backend: literal, literal direct, x:gsave/grestore, x:rotate/scale, bc/ec with fill/stroke, image
  and usexobj `@graphicN`, objects `pdf.objN`, `bann @pdf.lnkN`, dest arrays through objects with `@xpos`.
