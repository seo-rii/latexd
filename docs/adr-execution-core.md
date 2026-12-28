# ADR: A TeX-compatible execution core in Rust

Status: accepted for implementation, off by default. 2026-12-28.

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
Both can be selected explicitly.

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
2. DVI files of LaTeX documents equal those of the installed pdfTeX byte for byte.
3. The 100-paper corpus: page counts and ink overlap against pdfTeX runs of the
   same sources.
4. Resuming from any page snapshot gives the same output as a clean run.
5. The default changes only after gates 1 to 4 hold and the browser build stays
   within its size budget or has an agreed new one.
