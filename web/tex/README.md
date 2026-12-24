# TeX for WebAssembly

The browser-only viewer builds documents with pdfTeX, XeTeX, LuaTeX, dvips, BibTeX, Biber, Metafont and Ghostscript
themselves, compiled for WebAssembly. The daemon uses the same engines of TeX on macOS and Windows, where it cannot copy a
running process. This directory holds what is needed to compile it. The result is not part of the repository.

On Ubuntu 24.04:

```bash
sudo apt-get install --no-install-recommends clang lld llvm wasi-libc libclang-rt-18-dev-wasm32 \
  libc++-18-dev-wasm32 libc++abi-18-dev-wasm32 binaryen bison flex g++ make libpng-dev zlib1g-dev icu-devtools dpkg-dev \
  texlive-latex-extra texlive-science texlive-publishers texlive-pictures texlive-bibtex-extra \
  texlive-fonts-recommended texlive-fonts-extra texlive-plain-generic texlive-pstricks texlive-metapost \
  texlive-lang-korean texlive-lang-european texlive-lang-french texlive-lang-german \
  texlive-lang-italian texlive-lang-portuguese texlive-lang-spanish \
  texlive-lang-greek texlive-lang-cyrillic texlive-lang-czechslovak texlive-lang-polish \
  texlive-lang-arabic texlive-lang-chinese texlive-lang-other latex-cjk-chinese-arphic-gbsn00lp \
  latex-cjk-chinese-arphic-gkai00mp latex-cjk-chinese-arphic-bsmi00lp latex-cjk-chinese-arphic-bkai00mp \
  latex-cjk-japanese-wadalab latex-cjk-korean \
  texlive-xetex texlive-luatex biber cm-super lmodern tex-gyre fonts-lmodern fonts-texgyre fonts-texgyre-math \
  texlive-fonts-extra-links fontconfig
```

Then, with source packages enabled (`Types: deb deb-src` in `/etc/apt/sources.list.d/ubuntu.sources`):

```bash
mkdir -p target/tex/sources && cd target/tex/sources && apt-get source $(cat ../../../web/tex/sources.txt)
```

```bash
web/tex/compile.sh target/tex/sources target/tex/engine
```

Names behind that compile only some of the programs, such as `pdftex`.

```bash
node web/scripts/build-tex.mjs target/tex/engine
```

The last step writes `web/apps/viewer/static/tex`. A viewer that is built for the browser only
(`VITE_LATEXD_BROWSER_ONLY=true`) uses it when it is there, and otherwise the internal compiler of latexd.
`.github/actions/browser-tex` does the same for GitHub Pages and for the test in CI. The daemon needs the files in
`daemon` in the engine directory (see [its README](../../README.md#checkpoints-on-macos-and-windows)). Its runtime
knows exceptions only in their standard form, so `compile.sh` lets npm fetch a newer Binaryen, which translates them.

## How it works

- `compile.sh` compiles what the scripts in `engines` and `libraries` list. `system.c` and `include` replace what
  WebAssembly does not have, such as starting other programs. `setjmp.c` lets C code jump out of functions, with the
  exceptions of WebAssembly. LuaTeX and the code for pictures need this. `images.c` lets pdfTeX, LuaTeX, and
  xdvipdfmx take pictures that they compressed in an earlier run from a store. It shares the code for that with the
  native engines.
- `between_lines.sed` changes the main loop of pdfTeX and XeTeX. It calls the host when it has read a line of
  a file. There, everything that TeX knows is in global variables, so a copy of the memory is a checkpoint.
  `checkpoint.c` enters the main loop again after a host has restored such a copy. `engines/luahbtex.sh` and
  `include/latexd-lines.h` do the same for LuaTeX, whose main loop is written in C.
- `fonts.c` replaces fontconfig. XeTeX finds fonts by their names in a list that `build-tex.mjs` makes, or for the
  daemon `crates/tex-native-session/src/portable/fonts.rs`. `luatex.c`
  replaces the parts of LuaTeX that need sockets or call functions of other programs.
- XeTeX does not write PDF. xdvipdfmx makes it from the output. LaTeX with dvips, for PSTricks, is pdfTeX with
  another format. dvips turns its output into PostScript, and Ghostscript that into PDF, with the options of `ps2pdf`.
- `engines/gs.sh` compiles Ghostscript, which turns PostScript figures into PDF. The engines and xdvipdfmx start it as they
  do elsewhere, but `system.c` hands the command to the host. `figures.ts` in the viewer runs Ghostscript for it, does
  what the script `epstopdf` does, and keeps the figures for later runs.
- `engines/mf.sh` compiles Metafont and gftopk, for fonts that TeX Live has only as programs for Metafont. The engines
  would start the scripts `mktexpk` and `mktextfm` for these. With `include/latexd-scripts.h`, they ask the host instead,
  and `fonts.ts` in the viewer draws the font, once for all runs. No other command is run.
- `names.c` lets the programs ask the host where a file is, and `maps.sed` lets them ask for the lines of a font in the
  font map. Otherwise, each run would read a list of 100,000 files and a map with 31,000 fonts first. The daemon does not
  answer such questions, so there the engines read the lists of the installed TeX.
- `engines/biber.sh` compiles Perl with the modules of Biber that have parts in C into one program. It builds Perl for
  this machine first, which writes some of the C code, and changes the configuration with `biber/config.sh`. The parts
  in Perl are those of the installed packages, without their manuals. `biber/lib` replaces modules that call other
  programs or make numbers from the time, and those for the older encodings of Chinese, Japanese and Korean. They are
  tables in C, larger than everything else in Biber together. `biber/tables.pl` writes them into files, and a
  database fetches the one that it needs. `biber/start.pl` loads what every bibliography needs. The memory after that
  is the start of all runs, so only the first one takes longer.
- `build-tex.mjs` generates the LaTeX formats and puts packages and fonts into packs, which it compresses: GitHub Pages
  allows a site 1 GB, and this one takes about 945 MB. It names the large packages and families of fonts that are
  left out. The core packs have what the example, `common.tex` and `common-unicode.tex` use. The others are fetched
  when a document first asks for a file in them. LuaLaTeX prepares every font before its first use. The results for
  common fonts and the usual Korean ones are in the packs. Words are divided in the languages for which TeX Live has patterns installed here.
- `web/apps/viewer/src/lib/tex/system.ts` is the operating system that the engine sees. It hands out project
  files line by line, so the engine never holds text that it has not used yet. In the daemon,
  `crates/tex-native-session/src/portable` does this.
- `web/apps/viewer/src/lib/tex/programs.ts` decides which program a document needs, by the same rules as the daemon.
- `web/apps/viewer/src/lib/tex/engine.ts` decides when to take checkpoints and which one still fits the
  edited project, and runs TeX and BibTeX or Biber until the references are settled. A long build shows its finished
  pages early. `drafts.ts` decides when, and a copy of the engine that is told to end the document there writes them.
  `memory.ts` copies the memory of an engine for a checkpoint. It looks for the pages that are new with a few lines of
  WebAssembly, because loops in JavaScript take up to 20 times as long in some browsers.
- `web/apps/viewer/src/lib/tex/pictures.ts` keeps TikZ pictures that take long. When nothing else is to do, they are
  recorded with `crates/tex-native-session/tex/pictures.tex`, and then a draft shows all pages before the engine
  draws the pictures again.

The page never waits for the engine, which runs in a worker. At every checkpoint the worker looks for a newer
version of the project, for which it stops the running build.

## Tests

`pnpm -C web --filter @latexd/viewer-app test:tex` edits the example with every program and compares each result with
a complete build, byte by byte. `pnpm -C web test:e2e:wasm` uses the page in Chromium, Firefox and WebKit, which Safari has.
Add `--project chromium` for a single one. It tests the internal compiler in Chromium instead when there is no `static/tex`.

The engines throw exceptions in the older form of WebAssembly, which all browsers run. Firefox logs a warning about it.
`compile.sh` also makes engines with the newer form, for the daemon. The Firefox of Playwright has no optimizing compiler
for WebAssembly, so it takes about four times as long as the released one.
