# ADR: A TeX-compatible execution core in Rust

Status: implemented, off by default. 2026-12-29.

## Context

[The rendering plan](math-rendering-plan.md) leaves the "final engine decision"
open. The mini-kernel in `tex-vm` executes a growing part of TeX, but the visible
text still comes from two places: executed events and a scanner that reads the
source a second time. Packages and classes are replaced by hand-written shims,
and `tex-layout` imitates class layouts instead of running them.

A baseline over the 100 papers of the pinned corpus (release build of
`8a14046`, `latexd render-ir`, compared with the arXiv PDFs) shows the effect:

| Measure | Value |
| --- | --- |
| Papers that build | 100 |
| Exact page count | 10 |
| Page count within one page | 20 |
| Page count error, median | 15.7 % |
| Word recall, median | 92.2 % |
| Mean ink overlap per page, median | 0.13 |

An audit of all open plan items found more than 250 of them. Most of the
fidelity items (M13.3 to M13.8, M14.1 to M14.3, M15) are single cases of the same
two causes: TeX semantics that the mini-kernel lacks, and layout rules that the
original engine takes from boxes, glue, penalties and the output routine.

## Options

| | Option | Fidelity | Incremental reuse | Browser |
| --- | --- | --- | --- | --- |
| A | Extend the mini-kernel case by case | Grows slowly, each package needs a shim | Exists for the preamble | Works |
| B | Unmodified pdfTeX with format dumps or process snapshots | Exact | Needs hooks in a C program; one measured restore diverged | Needs a WASM build of a GPL program |
| C | A new Rust core with the semantics of "TeX: The Program" | Exact once verified | Built in: one state object, page-tracked tables | Same code, no separate program |

## Decision

Option C, as the crate `tex-engine`.

- It implements TeX82 from the published program, and e-TeX and pdfTeX behaviour
  from their manuals. No code of pdfTeX (GPL) or of the e-TeX change file is
  used. The licence of `tex.web` allows derived programs that do not carry its
  name.
- It runs the installed or bundled LaTeX kernel, classes and packages. There are
  no package shims.
- All state is in one object. Node memory, equivalents, the hash table, strings
  and fonts are in tables that remember which pages changed, so a snapshot copies
  only these. The engine can stop at any command boundary of the main loop.
- Every token and node carries a source position. Editor sync and the semantic
  layer read positions from boxes that were really typeset.
- File contents come from a host interface that also records failed lookups.

The mini-kernel stays the default until the new core passes the gates below.
Both can be selected explicitly; the daemon uses the new core with
`--compiler-bin engine`.

## Consequences for the plan

| Plan item | Covered by |
| --- | --- |
| M13.3 to M13.5 (Eqtb, save stack, mouth, macros) | `eqtb`, `getnext`, `expand`, `scan` |
| M13.6 and scanner retirement | No scanner exists in the new path |
| M13.7 snapshots | `paged`, `snapshot` |
| M13.8 LayoutIr | Shipped boxes with source positions |
| M14.1 to M14.3 math | `mathbuild`, `mathlist`, `align`, real AMS packages |
| M14.I1, I2 persistent sessions | Snapshots at page boundaries |
| M15 document fidelity | Real classes, line and page breaking |

M14.4 (OpenType math) is not finished. A second profile of the engine follows XeTeX.
The optional profile restores XeLaTeX, shapes native text, reads OpenType MATH
constants and embeds fonts. Full Unicode math layout is still open.
[The engine notes](engine-notes/README.md) have the design and the state.

## Gates

1. The TRIP test: log, DVI file and `tripos.tex` equal the reference, apart from
   memory statistics (`crates/tex-engine/tests/trip.rs`).
2. DVI files and transcripts of LaTeX documents equal those of the installed
   pdfTeX byte for byte.
3. The 100-paper corpus: page counts and pictures against pdfTeX runs of the same
   sources.
4. Continuing after an edit gives the same output as a clean run.
5. The default changes only after gates 1 to 4 hold and the browser build stays
   within its size budget or has an agreed new one.

| Gate | State | How to repeat it |
| --- | --- | --- |
| 1 | Holds. | `cargo test -p tex-engine --test trip` |
| 2 | Holds for all programs in `crates/tex-engine/tests/programs`: DVI or PDF text, transcript and written files. | `scripts/compare_tex_engine.py` |
| 3 | Holds for every paper that pdfTeX typesets on the test machine, see below, and for the 24 of 30 papers of a second set, drawn at random, that pdfTeX typesets. | `scripts/run_engine_comparison.py` in `latexd-tests`. The papers are not redistributable and not in this repository. |
| 4 | Holds for the edits below. | `cargo run --release -p tex-engine --example editrun -- --fmt FORMAT MAIN.tex` |
| 5 | Open. The engine is a second WASM file with its own size budget. Whether that is the agreed new budget, and whether the default changes, is a decision of the maintainers. | `node web/scripts/build-tex-engine.mjs` |

### Browser and daemon checks

With Rust 1.94.0 the gzip sizes were 1,648,132 of 1,650,000 bytes for the
default module (`a598fdf9`) and 1,079,836 of 1,100,000 for the engine
(`e475df55`). The optional XeLaTeX implementation runs in the daemon.
Chromium exercised an explicitly selected two-page XeLaTeX document with
`fontspec` after the session lookup fix (`03a33bb0`). An edit to page two
kept the first page's identity and content. PDF export worked before and
after the edit.

### Recheck with complete page sets

With `latexd` `8a8f37a6` and `latexd-tests` `b787c10c` under TeX Live 2023,
the development run found 88 equal page sets covering 2,881 pages. Ten
runs produced no PDF on either side and two produced only an engine PDF.
The holdout totals were 24 equal sets covering 438 pages and six without
PDFs on both sides. Neither set had a page difference or timeout. All
279 development edits and 87 holdout edits agreed with clean builds.
The stricter harness counts transcripts and auxiliary files separately.
These matched on 80 and 89 development runs respectively, and on 29 and
27 holdout runs. The development check covered 92 pages with a second
renderer. The earlier results below used a different installation and
comparison harness.

### The 100-paper corpus (earlier run)

pdfTeX (TeX Live 2023) and the engine typeset the same sources three times, with
the same `.bbl` files. Pages are compared at 50 dpi: a dark pixel in one picture
without ink within one pixel in the other is a difference.

| Papers | Result |
| ---: | --- |
| 88 | Same number of pages, no different pixel, equal transcripts, equal `.aux`, `.toc` and `.out` files. |
| 10 | No PDF with either program: a class or package is not installed (1010.2731, 1803.09742, 0707.1889, astro-ph/0302209, astro-ph/0501171, astro-ph/9805201, astro-ph/9812133, nucl-ex/0106015, quant-ph/0002077, quant-ph/0110143). |
| 1 | 1912.01703 needs `minted` with shell escape. Both programs stop after 100 errors with the same transcript. pdfTeX then writes no PDF, the engine writes the three finished pages. |
| 1 | hep-ph/0603175: pdfTeX ends with a fatal error about a link. The engine reports it and goes on, see below. |

That run with `latexd-tests` had 2881 pages from both programs and no difference. It took
264 s with pdfTeX and 263 s with the engine, on a machine with other work.

### Edits of the same papers

Each paper got five edits at random places in its text: a word more or less, a new
paragraph, a formula or an unknown command. After each edit, one more key was typed
at the same place. One session made all runs of a paper. After every pair, its pages,
source positions, transcript and written files were compared with those of a clean
run.

| | |
| --- | ---: |
| Papers with text to edit | 93 |
| Runs after an edit | 928 |
| Comparisons with a clean run | 464, all equal |
| Edit to the first new page, median / 95th percentile | 0.07 s / 0.29 s |
| Edit to the last page, median / 95th percentile | 0.21 s / 2.6 s |
| Clean run, median / 95th percentile | 3.9 s / 27 s |

The other seven papers have no text in the files that were read, because the class is
missing or the paper is an included PDF. One of the 465 edits has no result: it
deletes the `]` of a `pgfplots` option list, and pdfTeX does not end after it either.
Four processes shared four cores with other work, so the times are upper limits.

Later versions of the engine keep more. Two more series with other places and other edits had
465 and 279 edits, again all equal to clean runs, and so was one edit in each paper after the
step to 21-bit characters. In the series with 279 edits, later pages came from the
earlier run in 80 % of the runs, and the last page was ready after 0.10 s in half of them
(95th percentile: 2.0 s). The most common reasons for typesetting everything
again were an auxiliary file that is read soon after the edit, and an edit that is still visible
to a macro in the rest of the document.

### Browser

`crates/tex-engine-wasi` is the same engine for the viewer, opened with
`?compiler=engine`. Its size has [a budget of its
own](../web/benchmarks/tex-engine-cost-budget.json). The LaTeX files come from a
TeX Live tree at build time. The [viewer
description](../web/apps/viewer/README.md) has the commands and the limits.

## Known differences from pdfTeX

Choices:

- Errors for which pdfTeX ends the job, such as a link that starts in vertical
  mode, are errors after which the engine goes on.
- Limits on memory, strings, input levels and fonts are larger. A document that
  overflows them in pdfTeX may work here, and the statistics at the end of the
  transcript differ.
- With `unattended` (the daemon and the browser), a missing file, a question to the
  terminal and a missing end of the document are errors after which the job goes
  on, and the limit is 1000 errors.
- Object numbers, the names in font descriptors and the banner differ.

Remaining differences and limits:

- The [pdfTeX notes](engine-notes/pdftex.md) cover magnification, article
  threads, grid snapping, font logs, PDF statistics and space handling.
  Virtual fonts need more space comparisons. The timer advances by a
  deterministic host-configured step to keep replay reproducible.
- In the PDF files, slanted and extended fonts share one font with a text matrix,
  and included PDF files keep their own fonts.
- After an edit, the rest of the document is typeset again when PDF objects other
  than links were added or removed, or when lines were added or removed and a macro
  in the rest does more with a line number of that file than to store or report it.
  The same happens once for each new font of the document (one that only font
  expansion needs does not count), because `\font` defines a control sequence and the
  states differ from there on. Pages are kept only up to the place where the document
  reads a file of its own that has changed.
- Both the daemon and the browser use `tex-index`. Some unusual sort and
  line-wrapping cases still differ from MakeIndex.
- `tex-bibtex` runs BibTeX styles. The daemon uses installed Biber.
  The browser accepts an existing `.bbl` or builds a [numeric bibliography](../web/apps/viewer/README.md)
  for `biblatex` 3.19–3.21 with local databases and one reference section.
  A two-database example matched Biber 2.19–2.21 at 120 dpi in all 12 trials
  across two sorting options and an edit to the second database. Other styles and data still require a `.bbl`.
- The browser reads prebuilt PK files from the project or bundle. It cannot
  generate missing bitmap fonts.
- Papers in PostScript formats (`pstricks`) need LaTeX with `dvips`; the engine
  writes PDF or DVI only.
