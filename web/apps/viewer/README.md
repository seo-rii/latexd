# @latexd/viewer-app

`@latexd/viewer-app` is the SvelteKit shell for the embedded `latexd` browser viewer.

## Responsibilities

- Mounts `@latexd/viewer-core` inside a SvelteKit route.
- Owns the latexd-specific HTTP and WebSocket transport adapter.
- Produces the static frontend build served by the Rust daemon.
- Keeps app-level assets and shell concerns separate from the reusable viewer runtime.

## Commands

```sh
pnpm -C ../../ dev
pnpm -C ../../ check
pnpm -C ../../ build
```

For local SvelteKit development, run `latexd` separately and point the dev proxy at it with
`LATEXD_DEV_ORIGIN` if you are not using `http://127.0.0.1:4380`.

## Included PDF pages

Import a project folder containing an explicit relative PDF path, for example
`\includepdf[pages={3,1,3}]{appendix.pdf}`. The browser supports one-based
page lists, duplicates, reversed ranges, open ranges and `last`. The default
selection is page one. Full-page images are centered on the output sheet
without adding another printed page number.

Only an executed inclusion triggers the PDFium worker import. The optional
WebAssembly file is about 5.3 MB before transport compression. The worker
loads code from the viewer origin and reads the PDF from the project in
memory. Deploy the worker chunks, WASM asset and both files in
`licenses/pdfium/` with the viewer. An offline installation that needs PDF
inclusions must cache these assets before disconnecting.

The preview and export use the same opaque 144 dpi page images. This loses
selectable text, vector detail, links and interactive forms from the embedded
PDF. Inline PDF graphics, encrypted documents requiring a password and the
full set of pdfpages layout options are outside this feature.

- PDF conversion per build is limited to 64 MiB of PDF inputs, 128 source sheets and 32
  million source pixels. All pages of each referenced PDF are decoded.
- Each raster is limited to 4096 pixels per side and 8 million pixels in all.
  The selected output may contain up to 128 sheets and 48 million pixels,
  including repeated pages.
- A worker retains up to 16 MiB of PNGs from the last preparation, keyed by
  source contents. On failure the viewer keeps the last successful revision
  and its download link.

## TeX engine in the browser (experiment)

Browser-only mode can compile with [`crates/tex-engine`](../../../crates/tex-engine), the
TeX-compatible engine, in place of the one-shot `latexd-wasi` compiler. The engine runs the
real LaTeX kernel, classes and packages, and a later build starts from a snapshot before
the first changed page. It is off by default: nothing of it is loaded until it is chosen.

```sh
pnpm -C web build:tex-engine   # apps/viewer/static/tex-engine
pnpm -C web build:tex-files    # apps/viewer/static/texmf, needs TeX Live
pnpm -C web build
```

Choose **TeX engine (experiment)** under **Compiler** in the editor, or open the viewer with
`?compiler=engine`. The browser remembers the choice. `?compiler=wasi` goes back.

### TeX files

`build:tex-files` copies files of the local TeX installation. The result is git-ignored and
must not be committed. The licenses of the copied files apply when you publish them.
The script searches system trees by default and leaves out links that lead out of the trees.

- `--tree DIRECTORY` sets the trees to search. Repeat it in lookup order and include
  the installation trees needed to build the format.
- `--add DIRECTORY` adds a directory below a tree, such as `tex/latex/acmart`.
- `--document FILE` adds what a document of yours needs.
- `--only-documents` limits tree selection to what documents need.
- `--metafont NAME.DPI` runs the installed METAFONT in `ljfour` mode for one
  explicitly requested font and packs its GF bitmap and any missing TFM metrics.
  Repeat the option for each resolution. Use an alphanumeric name starting with
  a letter and a resolution from 72 to 2400 dpi.

This example prepares a 10 pt font at its design size and at 12 pt.

```sh
pnpm -C web build:tex-files --metafont cmtt10.600 --metafont cmtt10.720
```

For a classic font without an outline map entry the browser first looks for a
finished PK, then generates one in memory from a GF at the exact resolution.
At design size and the default resolution the files are `NAME.tfm` and either
`NAME.600pk` or `NAME.600gf`. These files can also be included in the project.
For the same file name, the project wins. To include files from a tree, use
`--document FILE` or add a directory such as `--add fonts/pk/ljfour/public/cm`.
The packer leaves out the rest of the printer cache. A document never starts
`mf` or `mktexpk`.

If a requested TFM or bitmap is missing, the TeX engine worker can run
a project `NAME.mf` file. Open a directory containing `main.tex` and
`shape.mf` in the browser's TeX engine viewer. An example is in
[the font fixture](test/fixtures/metafont). The TeX document can use
`\font\bitmap=shape \bitmap AAAAA` without a prebuilt TFM, PK or GF.
Edit `shape.mf` in the file selector to change the drawing. The worker
discards generated data on font edits and invalidates cached previews
even when the character metrics stay unchanged.

The interpreter uses physical design units for the TFM and device pixels
for the picture. It handles arithmetic, assigned coordinates, bounded
loops, `input` of project-relative font sources, straight segments, fills,
erasing and circular pens. Cubic paths can specify `controls` or connect
knots with `..` for automatic controls. Set a segment's tension with
`..tension 1.5..` or specify both ends with `..tension 1 and 2..`.
Tension defaults to one and must be at least 0.75. Use `..cycle` to
close a smooth loop or a straight edge to close an arch, as in
`(0,0)..(4,4)..(8,0)--cycle`.
Set a tangent before or after a knot with `{up}`, `{dir 60}` or `{3,4}`.
For example, `origin{up}..{right}(4,4)` draws a quarter arc. A direction
on one side applies to both sides of a smooth join. Use two directions
to make a corner or `{curl 0}` to set the endpoint curvature to zero.
A path can mix straight joins, explicit controls and smooth segments. An
automatic segment takes its tangent from a neighbouring explicit handle,
including across the start of a closed path.
For filled curves the rasterizer approximates `autorounding` by fitting
extrema to the pixel grid. Set it to 0 for unsnapped curves, 1 for axis
rounding or 2 for diagonal and axis rounding (the default).

Use a top-level `def` for statements or a top-level `vardef` for a single
expression. Each `expr` argument is evaluated once and can be a number
or a coordinate pair. Calls may nest up to 16 levels. For example,
`vardef padded(expr a) = a + 1pt# enddef;` makes `2padded(2pt#)` equal
to `6pt#`. A statement macro can define another macro, which keeps
the values of the outer call. Pass a variable or a subscript with `suffix`,
as in `def place(suffix k)(expr p) = z.k=p enddef; place(1)(origin);`.
A `text` parameter takes a whole parenthesized group of tokens, including
commas. For example, `def stroke(text p) = draw p enddef;` accepts a path.
Every occurrence is expanded separately and counts toward the execution limit.

Metrics are computed at 600 dpi. A PK request runs at its own resolution.
The worker keeps up to 32 results and 16 MiB in memory. The source limit
is 256 KiB including inputs. External processes and network lookups are
unavailable to the interpreter.

`tension atleast`, general macros, simultaneous
equations and the full Computer Modern source tree are outside this subset.
Polygon edges
and wide or curved strokes may round differently from METAFONT. Supply
the exact-resolution GF or PK when the reference raster is required.

GF conversion supports up to 256 character codes. Each file is limited to
4 MiB, each glyph to 4096 pixels on a side and all glyphs together to
16,777,216 pixels before trimming. A project bitmap change invalidates the
cached preview even if the TFM metrics stay the same.

Files are stored compressed under the digest of their contents. `index.json` maps kinds and
names to digests, so a missing file costs no request. The worker loads the format and the
files of a typical article at once, and others with synchronous requests when TeX opens
them. The viewer keeps them for later workers. The format belongs to one version of the
engine. After a change of the engine the viewer asks for a new `build:tex-files`.

### How it works

- [`crates/tex-engine-wasi`](../../../crates/tex-engine-wasi) is a WebAssembly module with
  exported functions for one document. It lives in a worker as long as the page.
- A build returns its pages with digests, its messages and the places of the source. The
  worker makes a PDF file for one page when that page comes near the window, and PDFium
  draws it at the size of the screen. Other pages keep their element and picture.
- The text of a drawn page, as PDFium reads it, follows the picture for screen readers. A
  click on a page selects the source of the text there.
- New text does not end the worker, unlike with `latexd-wasi`. A new worker would have to
  typeset the whole document, which took 2 to 3 s for the article below against 0.1 to
  0.2 s for an edit. A build that newer text has overtaken is still shown if it ends within
  a second. After that it stops at the next page, and the next build uses its snapshots.
- A worker that does not answer for 3 s then, for example in an endless macro, is
  replaced. A build may take 120 s in all.
- A failed download of the engine's files or of PDFium is reported, and the next build tries
  again. Opening another project starts without the files that the last one has written.
- The engine builds indexes, nomenclatures and glossaries in memory with
  [tex-index](../../../docs/engine-notes/index.md). It reads the entries that TeX
  writes, including custom glossaries, then reruns TeX when a result has changed.
  Rebuild the TeX files to include the index styles of the local installation.

### Bibliographies

The TeX engine runs BibTeX styles in the browser. For a project using
`biblatex` with `backend=biber`, a project-supplied `.bbl` takes precedence.
Without one, the worker can build a numeric bibliography from one or more
local `.bib` files. Rebuild the TeX files to include `biblatex` and `logreq`.
The [example project](test/fixtures/biblatex) lists references from two files
in citation order.

The worker recognizes the control files of `biblatex` 3.19–3.21 with the
standard numeric style and `sorting=none` or default `sorting=nty`.
Each `refsection` can have its own data sources, citation order and numbering.
Print a bibliography for every section with citations. To change the order
in a section, put `\printbibliography` inside `\begin{refcontext}[sorting=nty]`
and `\end{refcontext}`, or use `sorting=none` for citation order. Both lists can
appear in the same section. List each file once per section and use unique
citation keys. Keys can recur in other sections. For `nty` the first authors
must have distinct surnames, including when `nty` is the document default.

The project can have up to 256 plain-text `@article` and `@book` entries in
512 KiB across all distinct files. Up to 256 cited entries can appear across
the lists. A section with a different sort order emits both that list and
the default list used for citations, so its entries count twice.
Use one to three authors with two Latin names each (such as `Ada Bell` or
`Bell, Ada`), a title and a four-digit year. Articles need a journal and may
include a volume, number and page range. Books need a publisher and may
include a location. Use ASCII text without TeX markup.

The worker reads the citations TeX actually wrote, makes an in-memory
`.bbl` and reruns TeX. Editing any database or the document discards this file.
It never launches Biber. For other styles, options, database syntax, or
unresolved citations, supply a finished `.bbl` as the diagnostic requests.

### Limits

- Xindy styles are unsupported. An `imakeidx` command on one line can combine
  several generated `.idx` files. Quote a whole argument if it contains spaces
  and use `-o` for a relative `.ind` name. Shell commands remain disabled.
- Links of `hyperref` work in the downloaded PDF. The preview neither draws their frames nor
  follows them.
- The editor does not move the preview to the text at the cursor.
- Shell escape, PostScript, SVG and other files that pdfTeX does not read are not supported.
- TeX needs the stack of the browser. In a worker of Chromium 159 these were the largest
  tested depths that worked: 2000 nested boxes or `\left...\right`, 1000 superscripts or
  `minipage`s, 800 nested `\number`s, 700 fractions, 500 `tabular`s. Plain groups have no
  such limit. Deeper nesting ends in a message, and the next build starts a new instance.
- The module needs 270 MB of memory once the format is loaded, 510 MB for the article below
  and 880 MB for a generated article with 204 pages. The memory of a module never shrinks.
  The whole browser process of the page had 0.8 GB for the article below, and 1.35 GB after
  100 edits and a look at half of the pages.
- The viewer page still preloads the default compiler (1.6 MB).

### Sizes and times

| What | Bytes | Compressed |
| --- | ---: | ---: |
| Engine | 3,001,023 | 1,029,669 (gzip), 751,101 (Brotli) |
| LaTeX format | 6,914,067 | 1,160,952 |
| Index of the files | 309,473 | 125,592 |
| 115 files loaded before the first build | | 1,123,931 |
| All files of the default selection | 71 MB | 42 MB |
| PDFium, for the first drawing | 5,298,237 | 2,485,980 |

`benchmarks/tex-engine-cost-budget.json` limits the size of the engine. The default page
grows by 3 kB (gzip) for the choice.

Times are from Chromium 159 on a shared machine with 4 cores and a load of about 18, so they
are rough. The document is a generated article with 32 pages, 28 sections, formulas,
references and a table of contents. An edit adds a letter to a word of a paragraph. "Shown"
is the time from the input until the page is on the screen, as `latexdPreviewLatency()`
reports it. Medians of 15 edits:

| Build | Until pages are known | Shown | CPU time of the engine in Node.js |
| --- | ---: | ---: | ---: |
| Starter document, from an empty cache on the same machine | | 1.8 to 2.3 s | |
| Edit on page 2 | 176 ms | 443 ms | 52 ms |
| Edit on page 16 | 166 ms | 420 ms | 48 ms |
| Edit on page 31 | 166 ms | 467 ms | 49 ms |

These edits change one page. An edit that moves later pages typesets those as well, which
took up to 3 s here. The first build of the article took 2 to 3 s in the engine.

`latexd-wasi` typesets the same article as 29 pages and showed the same edits after about
3.1 s at the same load. Its pages come from another layout, so this is no comparison of
equal work.

### Tests

```sh
pnpm -C web test:e2e:engine
```

This builds the viewer, the engine and a small set of TeX files, and runs
`test/tex-engine.spec.ts` in Chromium. Without a TeX installation it skips the tests that need
one. `LATEXD_CHROMIUM` names a browser to use in place of the one that Playwright installs.
