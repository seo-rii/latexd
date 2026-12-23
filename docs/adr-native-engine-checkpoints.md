# ADR: Incremental previews from checkpoints of TeX engines

Date: 2026-12-23. Status: accepted; implemented for the daemon and the browser.

This settles the engine-selection gate that
[the format-dump experiment](./adr-native-pdftex-preamble-checkpoint.md) and
[the math rendering plan](./math-rendering-plan.md) left open.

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

Three more things are kept between runs, outside the engine:

- **Images.** pdfTeX and LuaTeX unpack a PNG file with transparency and compress it again in
  every run that places it, and `xdvipdfmx` compresses every picture. The library recognizes
  long streams by a hash of their contents and answers from a cache. It also remembers which
  streams a PNG file leads to, so that the engine does not even unpack a file that it has
  seen. The output stays the same byte for byte.
- **Earlier results.** When the project is again what it was in one of the last eight
  finished builds, for example after an undo, that build comes back without a run.
- **Checkpoints** end when they are too many, or when together they take more than an
  eighth of the main memory or 1 GiB. Those that save the least time go first.

XeLaTeX and LaTeX with dvips write a file that a second program converts to PDF. Drafts of
these engines are converted next to the running build.

The daemon splits the PDF into pages and names each page by what it paints. A page
that paints the same keeps its name, so the browser does not load it again. While a
build runs for longer than about half a second, a checkpoint is told to end the
document right there, which gives a PDF of the finished pages. This is repeated at least
every second as long as there are new pages, and in every pass, because later passes
correct the references. The viewer shows these
[drafts](./hmr-protocol.md#previewdraft) until the build commits. It draws pages with
pdf.js and exchanges only the pages that changed.

Pages behind a slow picture do not wait for it. When a build has spent more than 0.4 seconds
on TikZ or PGFPlots pictures that are not known yet, a run in the background records them:
it reads [`pictures.tex`](../crates/tex-native-session/tex/pictures.tex) at the beginning of the
document, writes each picture to a page of its own, and drops the other pages. The next builds
start a second run next to the real one. It goes through the whole document, but places these
pages where TeX would draw the pictures again. A picture is known by its source, the macros in it,
and the font, color, and width where it stands. All are forgotten when the preamble, a data
file, or a line with a definition changes. This only makes drafts. The document itself is
always typeset by an engine that knows nothing of this.

### Alternatives

- **Complete the internal engine.** For most papers it is years away.
- **Format dumps.** They save the preamble only, and lose open files.
- **A patched engine, as in TeXpresso.** The same idea of forked processes, but tied
  to one engine that must be built and shipped, with its own package bundle.
- **Tectonic or latexmk.** Correct, and a full build for every edit.
- **Stop when the document is the same again.** An edit near the start still typesets
  everything behind it. When the state after a page equals that of the previous build, the
  rest could be taken from there. An installed engine does not offer its state for a
  comparison, and its raw memory also differs where it does not matter, for example in
  addresses and buffers. The gain would also be small: when the document is the same again,
  the later pages that can be seen are already right. Drafts show the edited page early
  instead.

### Where a process cannot be copied

Windows has no `fork`, macOS does not preload libraries into programs that are signed with
the hardened runtime, and a browser starts no programs at all. There, the engine itself runs
as WebAssembly: pdfTeX, XeTeX, or LuaTeX, in the daemon with
[wasmtime](https://wasmtime.dev), and in the browser-only viewer in a worker. The host plays
the operating system and hands out input files line by line. All that such an engine knows is
one block of memory, so a copy of it is a checkpoint, together with the open files.
Checkpoints share the parts that are equal.

A copy of the memory does not include the stack of calls. We first unwound and rewound it
with Binaryen's Asyncify, which made TeX more than twice as slow. Now the main loop of TeX
calls the host when it has read a line. There, TeX keeps everything in global variables, so
nothing on the stack is needed again. This call is the only change to pdfTeX
([`between_lines.sed`](../web/tex/between_lines.sed)). XeTeX has the same main loop. That of
LuaTeX is written in C, and Lua code can run TeX inside of a call, so it calls the host only
when no such call is active. No checkpoint is possible while TeX
collects the argument of a macro, so an edit there continues from a line before the macro.
The same rules for passes, drafts, and images apply as on Linux.

The daemon uses the packages, fonts, and settings of the installed TeX Live, and only the
engines are those of TeX Live 2023. The first document waits for nothing: until the engine
is compiled and has its LaTeX format, which happens once, documents are typeset with the
installed engine. A document that starts another program, such as `kpsewhich` through
`\input|`, goes back to the installed engine too. BibTeX, biber, and `xdvipdfmx` are always
the installed ones.

Fonts have to be the ones that the installed engines would find:

- XeTeX finds them by name with Core Text on macOS and with fontconfig on Windows. The daemon
  lists the fonts in the same folders, with the names in their files, and the engine searches
  this list. XeTeX for macOS lets Core Text typeset fonts without OpenType tables. A document
  with such a font, or with a name that is not in the list, goes back to the installed engine.
- LuaLaTeX has an index of all fonts, which luaotfload makes when it runs for the first time.
  The daemon copies the index of the installed one. When luaotfload misses a font and begins to
  make a new index, the installed engine does the run. What luaotfload learns about a font is
  kept in a folder of the daemon, because compiled Lua code differs between the engines.

In the browser, XeTeX is followed by `xdvipdfmx`, and a document with BibLaTeX by Biber.
Biber is a Perl program, so the site has Perl with the compiled parts of Biber's modules in
one WebAssembly file. Loading the modules takes longer than most bibliographies. The memory
after that is kept, and every run starts from it.

The worker in the browser looks for messages at each checkpoint. A newer version of the
project stops the running build, unless neither it nor the build before has shown a page.
Someone who types without a pause therefore still sees pages change.
[`web/tex/README.md`](../web/tex/README.md) describes the parts. pdfTeX and LuaTeX are licensed
under the GPL. All of these are separate programs next to the daemon and the viewer, and
[`NOTICE.txt`](../web/tex/NOTICE.txt) points to its sources.

## Evidence

The decision was made with the 48 papers above. The checks below also use 44 more papers,
chosen in the same way with another seed. All 92 are listed in
[`native-papers.json`](../fixtures/arxiv-oracle/native-papers.json). They build with the
number of pages that the PDFs on arXiv have.

Every incremental PDF must equal the PDF of an independent clean build byte for byte,
apart from the document ID. There are 18 kinds of edits: words and letters, formulas,
paragraphs, sections with labels, footnotes, citations, references, figure sizes, exchanged
images, deletions, bibliographies, macros, page size and packages in the preamble, errors
and their repair, and a return to the original. A paper without citations or images, for
example, gets an added word or comment instead. This replaced 112 of the 1,656 edits, and
every kind still ran in at least 62 papers.

| Check | Result |
| --- | --- |
| 92 papers, 18 edits each, against clean builds | 1,655 of 1,656 identical; the other one makes TeX loop forever, in the clean build as well |
| 92 papers, 3 edits each, under the running daemon; each page against the complete PDF by pixels | 276 edits, 5,737 pages, none wrong; 4,951 pages reused |

Latency from saving a file until the daemon announces the pages, for these 276 edits, on a
container with four virtual cores and nothing else running:

| Milliseconds | Median | 90% | Longest |
| --- | --- | --- | --- |
| Edited page | 335 | 769 | 1,987 |
| Complete build | 538 | 1,877 | 16,681 |

The edited page came within one second in 260 of the 276 edits. Builds of more than ten
seconds occurred in three papers. One pass of plain pdfLaTeX alone takes 8, 14, and 34
seconds for them.

13 of the papers draw with TikZ. We edited each three times in its first third, three papers at a
time. In four of them, a build took more than two seconds. There, a draft with all pages was ready
after 0.5 to 4.3 seconds, and the document after 2.2 to 20.4:

| Seconds | All pages, recorded pictures | Document |
| --- | --- | --- |
| 2606.10983 | 0.5 to 0.7 | 13.7 to 15.9 |
| 2606.09904 | 2.9 to 3.1 | 9.0 to 20.4 |
| 2606.09930 | 3.6 to 4.3 | 8.3 to 8.8 |
| 2606.10913 | 1.2 to 1.6 | 2.2 to 2.3 |

We compared 15 complete drafts with the documents of the same builds. All had the same number of
pages, and they differed only in a few lines and letters that were moved by less than a pixel.
In the browser's engine, in Node.js, two edits of each of the first three papers had all pages
after 1.0 to 3.8 seconds, and the documents after 13.5 to 24.4.

A paper keeps up to 24 checkpoints. Together they occupied 150 to 290 MB in the papers that
we measured, because sleeping copies share most of their memory. The sum of the resident
sizes that tools like `top` show is about ten times as large.

The browser's engine built the first 48 papers without errors. In Node.js, 92 of 92 edits
were identical to clean builds, and an edit took 0.9 seconds in the median, 4.1 in nine of
ten cases, and 7.5 at most. After drafts and the reuse of images were added, we repeated
this with 42 edits of 14 papers. All were identical again, and no draft had a page that
differed from the finished document of its pass. The first pages came after 0.35 seconds in
the median and after 0.51 in nine of ten cases, and the complete document after 0.43 and
1.31. In a paper with large images, an edit near the start took 1.5 to 1.9 seconds, where
one pass from the beginning takes 53, and the edited page came after 0.13 to 0.32.

When XeLaTeX, LuaLaTeX, and Biber had been added to the browser, we took 23 of the papers
again, with up to three edits each. The papers were written for pdfLaTeX, and 12 of them were
also given to XeLaTeX and LuaLaTeX. All edits were identical to clean builds, and all
continued from a checkpoint. The three programs ran next to each other on four virtual
cores in Node.js:

| Browser engine, seconds | Edits | First pages, median and 90% | Complete document, median and 90% | Longest | Clean build, median |
| --- | --- | --- | --- | --- | --- |
| pdfLaTeX, 23 papers | 55 | 0.35 and 0.61 | 0.38 and 1.4 | 3.9 | 4.8 |
| XeLaTeX, 12 papers | 26 | 0.84 and 2.0 | 1.5 and 9.1 | 9.8 | 10.2 |
| LuaLaTeX, 12 papers | 26 | 0.74 and 2.7 | 3.1 and 8.6 | 20.4 | 15.0 |

Biber in the browser wrote the same `.bbl` files, byte for byte, as the installed one: for the
54 control files in the tests of Biber 2.19, and for 152 documents that we made from the 76
different `.bib` files of the papers, each with two of six styles. In 10 of them both stopped
with the same errors. None of the papers uses BibLaTeX itself. With four
at a time, a run took 0.66 seconds in the median and 2.8 in nine of ten cases. The longest took
81 seconds, for a database of 3.3 MB of which every entry was cited.

For macOS and Windows, we ran 24 papers with 6 edits each through the daemon's own copy of
pdfTeX on Linux. All 144 edits were identical to clean builds and took 0.65 seconds in the
median and 2.2 in nine of ten cases. With 12 papers that were written for pdfLaTeX but also
build with the others, we compared 45 edits with XeLaTeX and 48 with LuaLaTeX with clean
builds of the installed engines. The documents were the same, apart from the name of the
version, and from the size of the previous PDF, which one package writes into the metadata.
The final PDF took 2.5 seconds in the median with XeLaTeX and 1.7 with LuaLaTeX, and a clean
build 5.7 and 8.6. On the systems themselves, CI compares edits of small documents with clean
builds, requires that they continue from checkpoints, and tests what the daemon publishes.

The papers are not in the repository. To repeat the checks:

```sh
cargo build --release -p latexd -p tex-native-session --bin latexd --example differential
python3 -I scripts/check_native_papers.py CORPUS --fetch
python3 -I scripts/check_native_preview.py CORPUS/sources --edits 3
```

The [`Papers`](../.github/workflows/papers.yml) workflow runs the first check every week.

## Known limits

- A document that reads the size or time of a file with `\pdffilesize` or
  `\pdffilemoddate`, without reading the file, does not notice when it changes.
- The engine comes from the arXiv manifest, then from a `% !TeX program` line, then from
  packages in the main file that pdfLaTeX rejects, such as `fontspec`. A document for
  `latex` and dvips, such as one with PSTricks, is recognized only by the first two.
- Recorded pictures are those in the environments `tikzpicture`, `tikzcd`, `circuitikz`,
  `quantikz`, and `forest`, and those of `\tikz`. LaTeX with dvips has none. Pages behind other
  slow parts, such as large tables, still have to wait. In the browser, a new edit waits until
  the engine has finished the picture that it is drawing or recording.
- Shell escape stays restricted to the programs that TeX Live allows by default, such as the
  one that converts PostScript figures. Documents that need more (`minted` before its
  version 3, for example) build only if they ship the generated files. On macOS and Windows,
  and in the browser, only PostScript figures are converted without the installed engine.
- The preview requires the same packages as a build on the command line. Missing
  packages are reported as diagnostics.
