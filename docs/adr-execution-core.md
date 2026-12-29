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

M14.4 (OpenType math) is not covered: this core keeps the 8-bit character model
of pdfTeX.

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
| 3 | Holds for every paper that pdfTeX typesets on the test machine, see below. | Not in this repository: the papers are not redistributable. |
| 4 | Holds for the edits below. | `cargo run --release -p tex-engine --example editrun -- --fmt FORMAT MAIN.tex` |
| 5 | Open. The engine is a second WASM file with its own size budget. Whether that is the agreed new budget, and whether the default changes, is a decision of the maintainers. | `node web/scripts/build-tex-engine.mjs` |

### The 100-paper corpus

pdfTeX (TeX Live 2023) and the engine typeset the same sources three times, with
the same `.bbl` files. Pages are compared at 50 dpi: a dark pixel in one picture
without ink within one pixel in the other is a difference.

| Papers | Result |
| ---: | --- |
| 88 | Same number of pages, no different pixel, equal transcripts, equal `.aux`, `.toc` and `.out` files. |
| 10 | No PDF with either program: a class or package is not installed (1010.2731, 1803.09742, 0707.1889, astro-ph/0302209, astro-ph/0501171, astro-ph/9805201, astro-ph/9812133, nucl-ex/0106015, quant-ph/0002077, quant-ph/0110143). |
| 1 | 1912.01703 needs `minted` with shell escape. Both programs stop after 100 errors with the same transcript. pdfTeX then writes no PDF, the engine writes the three finished pages. |
| 1 | hep-ph/0603175: pdfTeX ends with a fatal error about a link. The engine reports it and goes on, see below. |

The runs took 2084 s with pdfTeX and 791 s with the engine, on a machine with other
work.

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

Later pages came from the earlier run in 65 % of the runs. The most common reasons
for typesetting them again were a changed number of lines (51 runs), other contents of
an auxiliary file (25) and a second change further down in the same file (25), which
only this test makes.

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

Not done:

- Article threads are shown in box displays but not written.
- `\pdfsnapy` does not move lines.
- `\mag` has no effect on PDF output.
- `\pdfspacefont` is stored only, and `\pdfelapsedtime` is always 0.
- `\ignoreprimitiveerror` is missing.
- The transcript does not name the map file and the font files that were used.
- After an edit, the rest of the document is typeset again when the number of PDF
  objects has changed, when the document loads another font (one that only font
  expansion needs does not count), or when lines were added or removed and a macro
  in the rest does more with a line number of that file than to store or report it.
- The daemon does not run an index program.
- Bibliographies for BibTeX are made by `tex-bibtex`. Those for Biber need the
  installed program in the daemon and are missing in the browser.
- The browser has no bitmap (PK) fonts.
- Papers in PostScript formats (`pstricks`) need LaTeX with `dvips`; the engine
  writes PDF or DVI only.
