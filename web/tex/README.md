# TeX for WebAssembly

The browser-only viewer builds documents with pdfTeX itself, compiled for WebAssembly. The daemon uses the
same engine on macOS and Windows, where it cannot copy a running process. This directory holds what is needed
to compile it. The result is not part of the repository.

On Ubuntu 24.04:

```bash
sudo apt-get install --no-install-recommends clang lld llvm wasi-libc libclang-rt-18-dev-wasm32 \
  libc++-18-dev-wasm32 libc++abi-18-dev-wasm32 binaryen bison flex g++ make libpng-dev zlib1g-dev dpkg-dev \
  texlive-latex-extra texlive-science texlive-publishers texlive-pictures texlive-bibtex-extra \
  texlive-fonts-recommended texlive-fonts-extra texlive-plain-generic texlive-lang-korean cm-super lmodern tex-gyre
```

Then, with source packages enabled (`Types: deb deb-src` in `/etc/apt/sources.list.d/ubuntu.sources`):

```bash
mkdir -p target/tex/sources && cd target/tex/sources && apt-get source texlive-bin zlib libpng1.6
```

```bash
web/tex/compile.sh target/tex/sources target/tex/engine
```

```bash
node web/scripts/build-tex.mjs target/tex/engine
```

The last step writes `web/apps/viewer/static/tex`. A viewer that is built for the browser only
(`VITE_LATEXD_BROWSER_ONLY=true`) uses it when it is there, and otherwise the internal compiler of latexd.
`.github/actions/browser-tex` does the same for GitHub Pages and for the test in CI. The daemon only needs
`pdftex.wasm` from the engine directory (see [its README](../../README.md#checkpoints-on-macos-and-windows)).

## How it works

- `compile.sh` compiles the sources of pdfTeX and BibTeX. `system.c` and `include` replace what
  WebAssembly does not have, such as starting other programs. `images.c` lets the engine take pictures that it
  compressed in an earlier run from a store. It shares the code for that with the native engines.
- `between_lines.sed` makes the only change to pdfTeX. Its main loop calls the host when it has read a line of
  a file. There, everything that TeX knows is in global variables, so a copy of the memory is a checkpoint.
  `checkpoint.c` enters the main loop again after a host has restored such a copy.
- `build-tex.mjs` generates the LaTeX format and puts packages and fonts into packs. The core pack has what the
  example and `common.tex` use. The others are fetched when a document first asks for a file in them.
- `web/apps/viewer/src/lib/tex/system.ts` is the operating system that the engine sees. It hands out project
  files line by line, so the engine never holds text that it has not used yet. In the daemon,
  `crates/tex-native-session/src/portable` does this.
- `web/apps/viewer/src/lib/tex/engine.ts` decides when to take checkpoints and which one still fits the
  edited project, and runs pdfTeX and BibTeX until the references are settled. A long build shows its finished
  pages early. `drafts.ts` decides when, and a copy of the engine that is told to end the document there writes them.

The page never waits for the engine, which runs in a worker. At every checkpoint the worker looks for a newer
version of the project, for which it stops the running build.

## Tests

`pnpm -C web --filter @latexd/viewer-app test:tex` edits the example and compares every result with a complete
build, byte by byte. `pnpm -C web test:e2e:wasm` uses the page in Chromium. It tests the internal compiler instead
when there is no `static/tex`.
