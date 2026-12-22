# ADR: Incremental previews from checkpoints of unmodified TeX engines

Date: 2026-12-22. Status: accepted; implemented for the daemon.

This settles the engine-selection gate that
[the format-dump experiment](./adr-native-pdftex-preamble-checkpoint.md) and
[the math rendering plan](./math-rendering-plan.md) left open, for previews on a
developer's machine. The internal engine remains the engine of the browser build.

## Context

The goal is a preview of ordinary arXiv papers that follows edits and never shows
a page that a full build would not produce. In December 2026 we took 48 papers
under Creative Commons licenses from arXiv and built each with every path that
latexd had. The reference was the paper's own engine, run until its references
settled.

| Path | Result on 48 papers |
| --- | --- |
| TeX Live, three passes | 45 built; the other 3 needed packages that were not installed |
| latexd with an external compiler | 14 built. BibTeX and biber ran in the wrong directory for the rest, and every edit was a full build |
| latexd's internal engine | 42 produced a PDF. 4 of them had the right number of pages |

The internal engine approximates LaTeX. Papers load dozens of packages that
program TeX itself, so closing the gap means a complete TeX, the e-TeX and pdfTeX
extensions, and their font and image handling. The external path was correct in
principle but not incremental.

## Decision

Run the installed pdfLaTeX, XeLaTeX, LuaLaTeX, or LaTeX with dvips, unmodified,
and make the running process itself resumable. A small library that is preloaded
into the engine ([`forkserver.c`](../crates/tex-native-session/shim/forkserver.c))
forks it at input lines. The sleeping copy is a complete checkpoint: macros, boxes,
fonts, open files, and the unfinished PDF are all in its memory.

After an edit, [`tex-native-session`](../crates/tex-native-session) compares what
each checkpoint has read with the new files, wakes the last one that is still
valid, and lets it continue. It repeats passes until everything that the last pass
read, including `.aux`, `.toc`, and `.bbl`, is unchanged. The result is therefore
defined by the same condition as a clean build.

```text
save ─► snapshot of the project ─► last valid checkpoint ─► engine continues ─► pages
                                        ▲                        │
                                        └── new checkpoints ─────┤
                                                                 └─► draft: finished pages so far
```

The daemon splits the PDF into pages and names each page by what it paints. A page
that paints the same keeps its name, so the browser does not load it again. While a
build runs for longer than about half a second, a checkpoint is told to end the
document right there, which gives a PDF of the finished pages. The viewer shows
these [drafts](./hmr-protocol.md#previewdraft) until the build commits. It draws
pages with pdf.js and exchanges only the pages that changed.

### Alternatives

- **Complete the internal engine.** The only way to run without TeX Live, and still
  needed for the browser. For most papers it is years away.
- **Format dumps.** They save the preamble only, and lose open files.
- **A patched engine, as in TeXpresso.** The same idea of forked processes, but tied
  to one engine that must be built and shipped, with its own package bundle.
- **Tectonic or latexmk.** Correct, and a full build for every edit.

## Evidence

Every incremental PDF must equal the PDF of an independent clean build byte for
byte, apart from the document ID. The edits of this first check insert words, formulas,
paragraphs, and sections with labels and references, break and repair the source, and
restore it.

| Check | Result |
| --- | --- |
| 48 papers, 7 edits each, against clean builds | 336 of 336 identical. The median build took 0.39 s instead of 2.95 s |
| 48 papers, 3 edits each, under the running daemon, twice with different edits; each page against the complete PDF by pixels | 288 edits, 5,854 pages, none wrong; 4,989 pages reused |

Latency from saving a file until the daemon announces the pages, for three edits in each
of the 48 papers, on a container with four virtual cores and nothing else running:

| Milliseconds | Median | 90% | Longest |
| --- | --- | --- | --- |
| Edited page | 295 | 1,045 | 3,945 |
| Complete build | 551 | 3,423 | 15,736 |

The edited page came within one second in 126 of the 144 edits and within two in 137.
Chromium painted it 0.3 to 1.0 seconds after the save in four of seven slower
papers. The others took about 1.8 s and 2.1 s, because of large images, and 4.2 s, because
of XeLaTeX. Each edit loaded one page of 0.1 to 0.3 MB.

A paper keeps up to 24 checkpoints. Together they occupied 150 to 290 MB in six papers,
because sleeping copies share most of their memory. The sum of the resident sizes that
tools like `top` show is about ten times as large.

The papers are not in the repository. To repeat the checks on a directory that
holds one directory per paper:

```sh
cargo build --release -p latexd
python3 -I scripts/check_native_preview.py CORPUS --edits 3
cargo run --release -p tex-native-session --example differential -- \
  CORPUS/paper main.tex pdflatex 8
```

## What is missing

In the order in which we expect it to matter:

1. **Stop when the document is the same again.** An edit near the start of a paper
   still typesets everything behind it. Drafts show the edited page early, but the
   build takes as long as before. When the state after a page equals that of the
   previous build, the remaining pages could be taken from there. The state of an
   engine process has no cheap comparison yet, so this needs a design first.
2. **XeLaTeX and dvips.** They have no drafts, because their PDF comes from a second
   program that converts the whole document. Converting page ranges would fix both
   the missing drafts and most of the remaining time, which is about four seconds in
   the one XeLaTeX paper of the set.
3. **Large images.** pdfTeX compresses PNG files with transparency again in every run
   that places them. In one paper this is most of the two seconds after an edit. The
   compressed images could be kept between runs, outside the engine.
4. **macOS and Windows.** Checkpoints need Linux with glibc and an engine that is
   linked dynamically. Other systems build correctly, but from the start.
5. **A larger and stricter gate.** 48 papers are few. The edits do not yet touch the
   preamble, floats, citations, `.bib` files, or figures, and under the daemon they only
   change prose. The gate should also run in CI from the external corpus repository.
6. **Limits of memory.** There is a limit on the number of checkpoints, not on their
   size.

## Known limits

- A document that reads the size or time of a file with `\pdffilesize` or
  `\pdffilemoddate`, without reading the file, does not notice when it changes.
- The engine comes from the arXiv manifest, then from a `% !TeX program` line, then from
  packages in the main file that pdfLaTeX rejects, such as `fontspec`. A document for
  `latex` and dvips, such as one with PSTricks, is recognized only by the first two.
- Shell escape stays off, so documents that need it (`minted`, for example) build
  only if they ship the generated files.
- The preview requires the same packages as a build on the command line. Missing
  packages are reported as diagnostics.
