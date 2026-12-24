# latexd

`latexd` is an experimental Rust workspace for incremental LaTeX compilation,
PDF preview, and browser-based source sync.

The project started as an arXiv-style preview pipeline: keep the last good
preview visible, rebuild only when inputs change, and expose enough structured
metadata for page reuse, source jumps, diagnostics, and future internal
rendering work.

## Status

`latexd` is usable as a development prototype. For real papers, run it with an
installed TeX Live: it keeps the unmodified pdfLaTeX, XeLaTeX, LuaLaTeX, or
LaTeX and dvips alive between edits, resumes it from a checkpoint before the
change, and publishes only the pages that look different. The pages are those of
a full build. This needs Linux with glibc. macOS and Windows need
[engines that you add](#checkpoints-on-macos-and-windows) for this. Without them,
every edit is typeset from the start there. See
[the decision and its measurements](./docs/adr-native-engine-checkpoints.md).

The [viewer on GitHub Pages](https://seorii.page/latexd/) does the same without
any installation, with pdfTeX, XeTeX, LuaTeX, dvips, BibTeX, and Biber compiled for WebAssembly.

The internal compiler needs no TeX installation. It can process a growing subset
of arXiv-like projects, but it remains a structured compatibility renderer
rather than a complete TeX typesetter. Its production path now lowers
RenderEvents through Document IR and PageDisplayList into PDF, with class-aware
page geometry, structured text and math layout, graphics, links, tables, and
source provenance for the supported subset.

Current focus:

- incremental build and preview infrastructure;
- arXiv-style project resolution and fixture coverage;
- semantic aux data for labels, citations, bibliography, and source sync;
- internal compiler smoke coverage against local oracle corpora;
- TeX-compatible font, math, line-breaking, and page-layout fidelity;
- renderer-neutral display lists and independently testable PDF/SVG backends.

See [`PROGRESS.md`](./PROGRESS.md), [`PLAN.md`](./PLAN.md), and
[`docs/real-rendering-plan.md`](./docs/real-rendering-plan.md) for the current
engineering plan. The single-execution VM migration is tracked in
[`docs/vm-semantic-foundation-plan.md`](./docs/vm-semantic-foundation-plan.md);
the dependent browser-delivery, TeX math, font, and persistent-session work is
tracked in [`docs/math-rendering-plan.md`](./docs/math-rendering-plan.md).

## Features

- Rust daemon for watching LaTeX projects and serving preview artifacts.
- Browser preview shell with WebSocket updates and source-preview bridge flows.
- Incremental previews with unmodified TeX engines, including BibTeX and biber,
  that show finished pages while a slow build is still running.
- Browser-only editor and preview with pdfLaTeX, XeLaTeX, LuaLaTeX, LaTeX with dvips, BibTeX,
  Biber, and the packages of TeX Live in WebAssembly.
- Internal TeX lexer, token model, VM, mini LaTeX bootstrap, semantic aux scan,
  Document IR, page layout, and structured PDF/SVG output.
- Checkpoint and page-reuse infrastructure for incremental rebuild work.
- Fixture suites for small documents, synthetic arXiv-style projects, and local
  arXiv oracle smoke tests.

## Repository Layout

- [`crates/latexd`](./crates/latexd): daemon, compiler orchestration, tests.
- [`crates/tex-native-session`](./crates/tex-native-session): resumable sessions
  of installed TeX engines.
- [`crates/tex-lexer`](./crates/tex-lexer): TeX tokenization.
- [`crates/tex-vm`](./crates/tex-vm): macro expansion and execution core.
- [`crates/tex-bootstrap`](./crates/tex-bootstrap): mini LaTeX bootstrap layer.
- [`crates/tex-aux`](./crates/tex-aux): semantic aux and bibliography scanning.
- [`crates/tex-render-model`](./crates/tex-render-model): shared events,
  Document IR, provenance, and PageDisplayList data types.
- [`crates/tex-fonts`](./crates/tex-fonts): TeX font resolution and TFM/Type1
  metrics for renderer-neutral layout.
- [`crates/tex-layout`](./crates/tex-layout): Document IR and page/display-list
  layout.
- [`crates/tex-pdf`](./crates/tex-pdf): PDF backend for display lists and
  prepared vector/raster assets.
- [`crates/tex-render-gs`](./crates/tex-render-gs): Ghostscript-backed raster
  renderer integration.
- [`web/`](./web): frontend `pnpm` workspace.
- [`fixtures/`](./fixtures): checked-in compatibility and smoke fixtures.
- [`docs/`](./docs): architecture, roadmap, test strategy, and design notes.

## Requirements

- Rust toolchain with Cargo.
- Node.js and `pnpm` for the web preview workspace.
- TeX Live with the engine and packages of your papers for previews with a native
  engine, and Ghostscript for papers that use `latex` and dvips. A C compiler
  builds the checkpoint library.
- TeX Live with `kpsewhich` and Computer Modern TFM/PFB files for TeX-compatible
  internal text and math metrics. The renderer falls back to standard PDF fonts
  when those files are unavailable, with lower visual fidelity.
- Ghostscript if you want the real raster/tile renderer path.
- Optional: `pdftotext`, `pdfinfo`, and `pdftoppm` for PDF text, page-count,
  and first-page raster oracle checks.

## Checkpoints on macOS and Windows

These systems cannot copy a running process, so the daemon runs the engines itself, compiled
for WebAssembly, with the packages and fonts of your TeX Live and of the system. They are
separate programs with [their own licenses](./web/tex/NOTICE.txt) and not part of latexd. Put
them where the daemon looks for them, on macOS with

```bash
curl --create-dirs --output-dir "$HOME/Library/Application Support/latexd/engines" -O "https://seorii.page/latexd/tex/engines/{pdftex.wasm,luahbtex.wasm,xetex.wasm,xdvipdfmx.wasm,icudt74l.dat}"
```

and on Windows with

```powershell
curl.exe --create-dirs --output-dir "$env:LOCALAPPDATA/latexd/engines" -O "https://seorii.page/latexd/tex/engines/{pdftex.wasm,luahbtex.wasm,xetex.wasm,xdvipdfmx.wasm,icudt74l.dat}"
```

The first is for pdfLaTeX and for LaTeX with dvips, the second for LuaLaTeX, and the last three are for XeLaTeX.
`engines/` next to the daemon and the directory in `LATEXD_ENGINES` work as well.
[`web/tex`](./web/tex) tells how to compile them. Without an engine and with MiKTeX, the
installed engine typesets every edit from the start. On macOS, that is also so for XeLaTeX with
fonts that need Core Text, which are those without OpenType tables.

## Quick Start

Install frontend dependencies:

```bash
pnpm -C web install
```

Build the frontend:

```bash
pnpm -C web build
```

Preview a paper with the installed TeX engine. The engine and the main file come
from `00README`, or from the sources when there is none. A line such as
`% !TeX program = xelatex` at the top of the document chooses the engine as well:

```bash
cargo run --release -p latexd -- serve --root path/to/paper
```

If a project has several documents, such as a paper and its supplement, choose the one to
preview:

```bash
cargo run --release -p latexd -- serve --root path/to/paper --main supplement.tex
```

A document can only start the programs that TeX Live allows, such as `makeindex` and the
`latexminted` of `minted` 3. Some packages, such as older versions of `minted`, need more. If
you trust the document, let it run any command:

```bash
cargo run --release -p latexd -- serve --root path/to/paper --shell-escape
```

Run the daemon against the bundled sample project with the internal compiler:

```bash
cargo run -p latexd -- serve --root fixtures/arxiv-basic --compiler-bin internal
```

With the internal compiler, the live preview uses render-IR display-list SVGs
when the debug artifact page count matches the compiled page count, while
keeping the legacy page PDFs as fallback artifacts:

```bash
cargo run -p latexd -- serve --root fixtures/arxiv-basic --compiler-bin internal
```

Then open:

```text
http://127.0.0.1:4380/
```

Useful development commands:

```bash
cargo test -q
cargo run -p latexd -- --help
pnpm -C web test
pnpm -C web dev
```

When developing the SvelteKit app directly, `pnpm -C web dev` proxies `/api`,
`/artifacts`, and `/ws` to `http://127.0.0.1:4380` by default. Override that
with `LATEXD_DEV_ORIGIN` if needed.

## arXiv Oracle Smoke Tests

The repository does not vendor full arXiv source archives or PDFs. Instead,
`fixtures/arxiv-oracle/cc0-smoke.json` describes a small local corpus, and
`scripts/fetch_arxiv_cc0_corpus.py` can download it into a separate local
directory.

Example:

```bash
python3 scripts/fetch_arxiv_cc0_corpus.py --output /tmp/latexd-arxiv-cc0
LATEXD_ARXIV_CC0_CORPUS=/tmp/latexd-arxiv-cc0 \
  cargo test -p latexd --test arxiv_oracle -- --ignored --nocapture
```

Use `LATEXD_ARXIV_ORACLE_STRICT=1` when you want the test to fail on oracle
threshold regressions. The oracle writes page-count, first-page raster
dimension/non-white-bbox/pixel-count fields, first-page raster diff bbox/pixel
metrics split into overlapping, oracle-only, and internal-only differences,
`cc0-smoke-report.json`, and per-case `*-oracle.txt`,
`*-internal.txt`, `*-internal.pdf`, `*-oracle-page-1.png`,
`*-internal-page-1.png`, `*-first-page-raster-diff.png`,
`*-display-list.txt`, `*-display-list.pdf`, `*-display-list-page-1.png`, and
`*-display-list-first-page-raster-diff.png` artifacts under
`$LATEXD_ARXIV_CC0_CORPUS/reports` by default; override this with
`LATEXD_ARXIV_ORACLE_REPORT_DIR`. The report's nested `display_list_render`
object records the same text, page-count, and first-page raster measurements for
the debug copy of the same `PageDisplayList` PDF used by the internal production
compiler. Strict mode gates the production internal PDF; the nested duplicate
measurements remain diagnostic consistency data.

## Documentation

- Architecture: [`docs/architecture.md`](./docs/architecture.md)
- Native engine previews: [`docs/adr-native-engine-checkpoints.md`](./docs/adr-native-engine-checkpoints.md)
- Roadmap: [`docs/roadmap.md`](./docs/roadmap.md)
- Testing strategy: [`docs/testing-strategy.md`](./docs/testing-strategy.md)
- Real rendering plan: [`docs/real-rendering-plan.md`](./docs/real-rendering-plan.md)
- VM semantic foundation plan: [`docs/vm-semantic-foundation-plan.md`](./docs/vm-semantic-foundation-plan.md)
- Native math and browser delivery plan: [`docs/math-rendering-plan.md`](./docs/math-rendering-plan.md)
- Real rendering accepted structure: [`docs/real-rendering-accepted-structure.md`](./docs/real-rendering-accepted-structure.md)
- Rendering design question: [`docs/real-rendering-design-question.md`](./docs/real-rendering-design-question.md)
- HMR protocol: [`docs/hmr-protocol.md`](./docs/hmr-protocol.md)
- Contributor notes: [`docs/contributor-notes.md`](./docs/contributor-notes.md)
- Frontend guide: [`web/README.md`](./web/README.md)

## Contributing

Contributions are welcome, but the project is still architecture-heavy. Before
large changes, read [`CONTRIBUTING.md`](./CONTRIBUTING.md) and prefer small,
test-backed patches.

Good first areas:

- focused regression fixtures;
- diagnostics and error classification;
- documentation cleanup;
- small internal compiler compatibility fixes;
- tests around source sync and semantic aux behavior.

## License

`latexd` is licensed under the [MIT License](./LICENSE).
