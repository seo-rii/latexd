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
  every run that places it, and `xdvipdfmx` compresses every picture, although with the lowest
  level that zlib has, because the PDF is only a preview. The library recognizes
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

### Which engine

The engine comes from the arXiv manifest, then from a `% !TeX program` line, then from packages and
options in the main file that pdfLaTeX rejects, such as `fontspec`, `luacode`, `pstricks`, or
`dvips`. Without any of these, it is pdfLaTeX. When pdfLaTeX then says that a package needs
another engine, for example because a class of the project loads `fontspec`, the build starts again
with that one. The daemon keeps it until the preamble, a class, or a package of the project
changes.

We took 83 of the [papers for other engines](#papers-for-other-engines) without their manifests.
The main file was found in all of them. The rules above gave 56 another engine than their
authors had used, always pdfLaTeX, and 48 of these have no errors with it. Five need another
engine, which they now get. Three have characters that pdfLaTeX does not know, which it reports
as errors.

### Programs that a document starts

TeX Live lets every document start a few programs, such as `makeindex`, `repstopdf`, and
`latexminted`. The user can allow all commands with `latexd serve --shell-escape`, which `minted`
before its version 3 needs, for example. A project cannot ask for this itself.

The engine does not see which files another program reads. A program that TeX Live allows works on
files that TeX has written or looked for before, so all files that TeX has only looked for count as
read when such a program starts. For other commands, that is each file of the project that TeX has
not read itself, and each that the command names. When one of them changes, the run continues from a
checkpoint before the command, and a checkpoint behind a command never comes back once its input
has changed, because the files that the command wrote are gone. What a program writes
is kept for the next pass, which runs if TeX has looked for one of these files. Commands end with
the run that has started them.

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
installed engine. BibTeX, biber, and the programs that a document starts are always the installed ones.
`xdvipdfmx` runs like the engines, because the installed one would compress all images and
convert all figures again after each edit. For figures it starts the installed Ghostscript. The
installed `xdvipdfmx` takes over when it cannot convert a document.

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
chosen in the same way with another seed. Those for other engines and for BibLaTeX
[follow below](#papers-for-other-engines), and [so do manuals](#manuals-for-lualatex) that were written for LuaLaTeX.
All papers are listed in
[`native-papers.json`](../fixtures/arxiv-oracle/native-papers.json). The first 92 build with
the number of pages that the PDFs on arXiv have.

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
with the same errors. With four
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
builds, requires that they continue from checkpoints, and tests what the daemon publishes. It
also edits [some of the papers](#on-macos-and-windows).

### Papers for other engines

All but two of these 92 papers are for pdfLaTeX, and none of them uses BibLaTeX itself. To find
others, we looked at the PDFs of 1,346 recent papers under open licenses. arXiv had made 1,302
of them from their sources: 1,236 with pdfLaTeX, 39 with XeLaTeX, 27 with LaTeX and dvips, and
none with LuaLaTeX. We took all of the 66 that are not for pdfLaTeX, apart from three that need
packages which were not installed, and 19 for pdfLaTeX that use BibLaTeX. Ten of the papers for
XeLaTeX load `fontspec` and also build with LuaLaTeX, and stand in for the papers that we did
not find.

Every edit was compared with a clean build, three papers at a time on four virtual cores. All
were identical, with six edits of each paper for the installed engines, and with four for the
daemon's own engines, which ran on Linux here:

| Installed engines, seconds | Edits | Median and 90% | Longest | First build, median |
| --- | --- | --- | --- | --- |
| XeLaTeX, 38 papers | 228 | 0.71 and 2.4 | 5.6 | 2.7 |
| pdfLaTeX with BibLaTeX, 19 papers | 114 | 0.70 and 2.1 | 3.9 | 4.9 |
| LaTeX with dvips, 25 papers | 150 | 0.89 and 2.1 | 9.4 | 1.8 |
| LuaLaTeX, 10 papers | 60 | 2.4 and 6.2 | 12.5 | 7.4 |

| Engines for macOS and Windows, seconds | Edits | Median and 90% | Longest | First build, median |
| --- | --- | --- | --- | --- |
| XeLaTeX, 38 papers | 152 | 1.4 and 4.2 | 11.3 | 5.2 |
| pdfLaTeX with BibLaTeX, 19 papers | 76 | 0.86 and 2.7 | 7.5 | 8.3 |
| LaTeX with dvips, 25 papers | 100 | 0.89 and 2.2 | 14.3 | 2.0 |
| LuaLaTeX, 10 papers | 40 | 2.4 and 9.9 | 15.6 | 11.7 |

We also compared the number of pages with the PDFs on arXiv, for all 82 papers. 78 have the same
number. For two, the PDF on arXiv is made of two documents, and the pages of both together are as
many. The other two papers come with a bibliography from a newer version of BibLaTeX than the
installed one, and without the database. They have two pages less.

Under the running daemon, 84 of the papers for all engines got three edits each, or fewer if
they have little text. We compared each page of the preview with the complete PDF by pixels
again: in 243 edits with 5,662 pages, none was wrong. This found two mistakes, which are
corrected now. The daemon did not split a PDF with references to objects that do not exist, and
the tool that draws the pages for this check could not draw some of the fonts, for which it now
asks a second one.

The browser's engine got up to three edits of each paper in Node.js. All were identical to clean
builds again. The last row has the papers with BibLaTeX, two of them for XeLaTeX, without the
`.bbl` files that they come with, so that Biber runs:

| Browser engine, seconds | Edits | First pages, median and 90% | Complete document, median and 90% | Longest | Clean build, median |
| --- | --- | --- | --- | --- | --- |
| XeLaTeX, 38 papers | 111 | 0.94 and 2.6 | 1.3 and 4.0 | 12.2 | 6.8 |
| pdfLaTeX with BibLaTeX, 19 papers | 57 | 0.43 and 0.65 | 0.96 and 2.3 | 3.8 | 7.9 |
| LuaLaTeX, 10 papers | 30 | 1.1 and 5.9 | 2.8 and 11.3 | 38.8 | 17.7 |
| LaTeX with dvips, 25 papers | 75 | 1.2 and 2.2 | 1.3 and 2.5 | 7.0 | 4.1 |
| With Biber, 17 papers | 51 | 0.46 and 0.68 | 1.0 and 2.0 | 2.8 | 8.1 |

LuaLaTeX needs the most memory. In a paper with fonts for Chinese, Japanese, and Korean, the
engine occupied 324 MB and its checkpoints another 532.

These papers led to several corrections. Checkpoints behind a converted PostScript figure
expected a file that the next run had dropped. XeTeX as WebAssembly repeated its greeting when it
continued, which became text inside of a `filecontents` environment. Edits of such an environment
were not followed at all, and in the browser, BibTeX did not see databases that a document
writes. `xdvipdfmx` converted all PostScript figures again after each edit. Now it keeps them, and
an edit of a paper with 48 of them takes 0.8 to 1.3 seconds, and a clean build 7.9. On macOS and
Windows, the installed `xdvipdfmx` would compress all images again. For one paper that takes 28
seconds on Linux. With the daemon's own, a whole edit takes 3.4 to 4.1. There, checkpoints of
XeTeX also ended whenever the daemon wrote its list of fonts again, even without a change.

### Papers drawn at random

The papers above were chosen: they had to build here, or to use a certain engine. To see what
happens with any paper, we took the first 1,300 records of two days in the metadata of arXiv, and
kept the 1,005 recent papers under Creative Commons licenses. We shuffled them and took the first
160. 12 of them were submitted as PDF only. The other 148 are all listed in
[`random-papers.json`](../fixtures/arxiv-oracle/random-papers.json): 138 for pdfLaTeX, six for
XeLaTeX, and four for LaTeX with dvips.

All 148 were typeset, and every edit was again compared with a clean build of the installed engines:

| Random papers | Papers | Edits | Identical |
| --- | --- | --- | --- |
| Installed engines | 148 | 888 | 888 |
| Engines for macOS and Windows, on Linux | 148 | 296 | 296 |
| Browser engine, in Node.js | 148 | 444 | 444 |

An edit took 0.40 seconds in the median with the installed engines, 1.3 in nine of ten cases, and
4.9 at most, in the 93 papers that we took last. With the engines for macOS and Windows, it was
0.47, 1.4, and 10.1 seconds in all papers. The browser's engine is compared with clean builds of its
own. It took 0.51, 1.6, and 6.4 seconds with two papers at a time, where clean builds took 4.2, 13,
and 36. The edited page was there after 0.42, 0.77, and 2.7 seconds.

Under the running daemon, the papers got 435 edits with 10,406 pages. 9,225 of the pages were
taken from the version before, and none was wrong. For the first 55 papers, one at a time, the
edited page was there after 0.33 seconds in the median, 0.62 in nine of ten cases, and 1.7 at
most, and the complete document after 0.51, 1.5, and 9.7. In 161 of these 165 edits, the page
came within a second.

These papers showed two mistakes, which are corrected now:

- One paper had no pages in the preview. It switches the compression of PDFs off. pdfTeX then
  writes comments between the objects, and the library that splits the PDF lost all of them.
- Two papers lost most of their references, and with them one or two pages. RevTeX writes a small
  database of its own, so latexd started BibTeX, but the authors had not submitted the other
  database. The result replaced the finished `.bbl` file. Now that file stays when BibTeX does not
  find a database and has fewer entries.

In the browser, eight of the papers had no PDF at first, and two more had errors. They use fonts or
packages that the site did not have, because it would have become too large for GitHub Pages:
Source Serif, XCharter, EB Garamond, Thai, Greek, `ctex`, `glossaries-extra`, and the font `bbm`, for
which TeX Live has no outlines. This led to three changes:

- The packs on the site are compressed, and have nearly all fonts and packages of TeX Live now. Its
  build names those that it leaves out.
- Metafont and `gftopk` run in the browser, and draw fonts that have no outlines. Of 207 such fonts,
  205 were identical to those that the installed programs draw. One uses random numbers, and the
  other needs a file that the document itself would have to write.
- More fonts made the list of files and the font map so long that reading them at each start took a
  noticeable part of short runs. Now the engines ask the host for single names and fonts. All 148
  papers have the same PDF with this and with the whole font map, and building them all took 895
  seconds instead of 991.

The second mistake above was in PDFs that looked complete, and clean builds had it as well. With
`--references`, the check of the daemon therefore also compares the words of the first preview with
those of the PDF on arXiv now. Three of the 148 papers differ. Two of the PDFs are made of two
documents. For the third, arXiv used the `.bbl` file of the authors, which belongs to an older
text, and latexd makes a new one from their database.

After these corrections, we drew another 45 of the 845 papers that no check had used. 42 have
TeX sources, and all of them were typeset. 252 edits with the installed engines and 126 with the
browser's were identical to clean builds. Under the daemon, none of the 2,471 pages after 126 edits
was wrong, and the edited page was there after 0.33 seconds in the median, 0.69 in nine of ten
cases, and 2.6 at most. We could compare 40 of them with the PDFs on arXiv, and 37 have as many
pages and the same words. One PDF there has the supplement behind the paper, and two papers have one
or two pages more with TeX Live 2025, as they do here with that of 2026. In the browser, one of the
42 shows its listings without colors, because `minted` cannot start a program there.

The slowest of these papers, for XeLaTeX, has 250 MB of pixels in PNG files. `xdvipdfmx` computed a
filter for all of them in every run, although their compressed form was known. It has an option to
leave the filter out, which makes the PDF between 3% smaller and 37% larger. An edit of this paper
takes 1.2 to 1.3 seconds now instead of 2.5 to 3.0, and in the browser 1.8 instead of 3.4. After this
change, 192 edits of all 48 papers for XeLaTeX were identical again, and 42 edits in the browser.

### Manuals for LuaLaTeX

The papers for LuaLaTeX above were written for XeLaTeX. Documents that run Lua code are
the manuals of packages for LuaLaTeX in TeX Live. We took 48 of them. 28 could be used: the others
need fonts or files that were not installed, or other programs, one was not finished after ten
minutes, and three give another PDF each time, also without latexd. Each got six edits, and up to
three in the browser's engine:

| Seconds | Edits | Median and 90% | Longest | First build, median |
| --- | --- | --- | --- | --- |
| Installed LuaLaTeX | 168 | 0.69 and 2.8 | 14.4 | 3.8 |
| Engine for macOS and Windows | 168 | 1.2 and 4.6 | 20.5 | 5.9 |
| Browser engine in Node.js | 66 | 1.0 and 3.9 | 9.0 | 10.3 |

With the installed engine, all edits were identical to clean builds. The engine for macOS and
Windows ran on Linux, where we could compare it with clean builds of the installed LuaLaTeX. 162
edits were identical. The other six are of one manual that prints the date with `os.date`, which
this engine takes from the fixed time of the comparison. In the browser's engine, 22 of the
manuals have text for these edits, and all were identical to clean builds of the same engine. One
more makes no PDF there, because its font is not on the site.

We also edited the manuals under the daemon, three times each, and compared each page of the
preview with the same page of the complete PDF. None of the 72 edits of 24 manuals showed a wrong page. The edited page was visible after
0.40 seconds in the median and 0.76 in 90%, and the whole document after 0.54 and 1.8. Three of the
other four have no text for these edits, and one tells that it needs `--shell-escape`.

None of the papers uses MetaPost, and this had hidden a mistake: it did not work at all in
LuaTeX as WebAssembly, in the browser and for macOS and Windows. It fills its tables inside of
assertions, and these were left out when it was compiled. The manuals also showed that this
LuaTeX could not read archives, that the site had neither the files of MetaPost nor the modules
in `scripts`, that the index was missing in builds without checkpoints, and that an archive could change
unnoticed.

### Other documents

Not every document is a paper. We wrote twelve of other kinds: Korean with `kotex` for all three
engines and with the class `oblivoir`, Chinese, three talks with Beamer, two theses with nine
chapters in `\include`, an index and a bibliography, a CV, and an exam. All 216 edits with the
installed engines were identical to clean builds, and so were 36 in the browser's engine. This also
led to two changes of the site. It has all Korean fonts now that packages choose on their own, and
what LuaLaTeX makes of the Korean and of five other families of fonts. For STIX Two, making that
took six seconds.

Talks take longest. Some themes of Beamer draw a dot for every frame on each page, so TeX needs 5.6
seconds for one pass over a talk with 42 pages. Edits of it take 3.2 seconds in the median until all
later pages are typeset again. The browser's engine has the edited page after 0.4 to 0.9 seconds.

### Long sessions

We edited one paper 300 times under the daemon, without a pause. From the 25th edit on, the 24
processes with checkpoints took 152 to 170 MB, the daemon 82 to 111 MB, and the files 50 to 73 MB,
and the edits did not become slower. With two larger papers and up to 108 edits, the daemon stayed
below 190 and 460 MB. In Chromium, 400 edits of the first paper took the page from 584 to 598 MB.

### Other browsers

The tests of the page run in Chromium, Firefox and WebKit. At first, two of them took too long in
WebKit. 80 to 90% of its time went into checkpoints, namely into the loop that looks for the pages
of the memory that have changed. In Chromium, this loop was fast or slow by chance. It is a small
function in WebAssembly now:

| Seconds | WebKit | Chromium |
| --- | --- | --- |
| The example, first build | 3.0 instead of 7.5 | 3.2 instead of 5.4 |
| A short document for XeLaTeX | 0.85 instead of 4.4 | 0.85 instead of 2.3 |

The Firefox of Playwright cannot optimize WebAssembly. In the released Firefox 162, the example
takes 2.5 seconds, and edits of it 0.13 to 0.16.

### On macOS and Windows

In pull requests, the `Papers` workflow edits a sixteenth of the papers on the virtual machines
of GitHub, with TeX Live 2026: seven for pdfLaTeX, three for XeLaTeX, and one for LaTeX with dvips.
On both systems, all 66 edits were identical to clean builds. 64 of them continued from a
checkpoint, and the others started at the beginning. In milliseconds:

| Paper | macOS, median and longest | Clean build | Windows, median and longest | Clean build |
| --- | --- | --- | --- | --- |
| 2601.15960 | 1,061 and 1,719 | 8,813 | 778 and 1,524 | 5,878 |
| 2605.31405 | 488 and 1,133 | 2,940 | 426 and 870 | 2,688 |
| 2606.09973 | 1,504 and 3,951 | 15,868 | 1,082 and 2,585 | 9,027 |
| 2606.10256 | 355 and 900 | 2,646 | 224 and 561 | 1,574 |
| 2606.10476 | 393 and 716 | 1,172 | 142 and 310 | 603 |
| 2606.10744 | 494 and 1,745 | 2,788 | 264 and 1,053 | 2,245 |
| 2608.13374 | 4,049 and 7,114 | 14,349 | 1,648 and 3,598 | 8,278 |
| 2611.38156, XeLaTeX | 845 and 1,227 | 2,449 | 450 and 677 | 1,851 |
| 2611.39048, XeLaTeX | 35,935 and 85,672 | 123,179 | 17,991 and 42,757 | 65,785 |
| 2611.39684, XeLaTeX | 1,923 and 2,290 | 6,255 | 896 and 1,308 | 4,829 |
| 2611.40558, dvips | 2,048 and 2,658 | 3,266 | 2,306 and 2,624 | 3,256 |

2611.39048 makes a tagged PDF, for which this version of LaTeX does much more than that of 2023:
one pass takes 16 seconds on Windows, and about a third of it comes behind the last page, where
LaTeX writes the structure of the document. The daemon shows the edited page long before. On
Linux, with the same TeX Live, it came after 0.7 to 0.8 seconds with the installed engine and
after 1.4 to 2.2 with that for macOS and Windows, and the document after 12 to 24 and 23 to 44.
The first build took 67 and 127. Before, the daemon could not split a tagged PDF of this version
into pages, because each page refers to the structure of the whole document.

With TeX Live 2026, 19 of 20 manuals for LuaLaTeX build with the engine for macOS and Windows, on
Linux. All 114 edits were identical to clean builds of this engine. On the systems themselves, the
workflow takes the ten manuals in
[`lualatex-manuals.json`](../fixtures/arxiv-oracle/lualatex-manuals.json).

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
- A document that works with several engines and does not tell which one is typeset by
  pdfLaTeX, so its fonts and pages can differ from what the author sees. A line such as
  `% !TeX program = xelatex` helps.
- Recorded pictures are those in the environments `tikzpicture`, `tikzcd`, `circuitikz`,
  `quantikz`, and `forest`, and those of `\tikz`. LaTeX with dvips has none. Pages behind other
  slow parts, such as large tables, still have to wait. In the browser, a new edit waits until
  the engine has finished the picture that it is drawing or recording.
- In the browser, a document can start no programs, apart from the conversion of PostScript
  figures. `minted` works there only with the files that it has generated elsewhere.
- The preview shows one document of a project. The PDF of a paper on arXiv can also contain a
  supplement with its own main file, as in four of the 322 papers. `--main` chooses the document.
- With `--shell-escape`, a command that reads files outside of the project, or data from the
  network, is not repeated when these change.
- We found no papers for LuaLaTeX, so it was measured with manuals and with papers for XeLaTeX.
  In the browser, it takes the longest and needs the most memory.
- The preview requires the same packages as a build on the command line. Missing
  packages are reported as diagnostics.
