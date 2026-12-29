# latexd

`latexd` is an experimental Rust workspace for incremental LaTeX compilation,
PDF preview, and browser-based source sync.

The project started as an arXiv-style preview pipeline: keep the last good
preview visible, rebuild only when inputs change, and expose enough structured
metadata for page reuse, source jumps, diagnostics, and future internal
rendering work.

## Status

`latexd` is usable as a development prototype. The daemon has three ways to
compile, chosen with `--compiler-bin`:

| Value | What it does |
| --- | --- |
| A path or a name such as `pdflatex` | Runs an installed LaTeX for each build. |
| `internal` | The structured compatibility renderer. It lowers RenderEvents through Document IR and PageDisplayList into PDF and SVG, and imitates classes and packages. It is also what the browser runs. Page breaks differ from LaTeX in most papers. |
| `engine` | The [TeX-compatible engine](#the-tex-compatible-engine). It runs the installed LaTeX kernel, classes and packages, and typesets only what follows an edit. New and not the default. |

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
- External compiler support for realistic `pdflatex`-style workflows.
- TeX-compatible engine with snapshots, source positions and PDF output.
- Internal TeX lexer, token model, VM, mini LaTeX bootstrap, semantic aux scan,
  Document IR, page layout, and structured PDF/SVG output.
- Checkpoint and page-reuse infrastructure for incremental rebuild work.
- Fixture suites for small documents, synthetic arXiv-style projects, and local
  arXiv oracle smoke tests.

## Repository Layout

- [`crates/latexd`](./crates/latexd): daemon, compiler orchestration, tests.
- [`crates/tex-engine`](./crates/tex-engine): TeX-compatible engine with e-TeX
  and pdfTeX behavior, independent of the crates below.
- [`crates/tex-engine-wasi`](./crates/tex-engine-wasi): the same engine for the
  browser viewer, as an experiment.
- [`crates/tex-opentype`](./crates/tex-opentype): OpenType fonts for the XeTeX
  profile of the engine. So far it finds fonts by name; it does not shape text.
- [`crates/tex-lexer`](./crates/tex-lexer): TeX tokenization.
- [`crates/tex-vm`](./crates/tex-vm): macro expansion and execution core.
- [`crates/tex-bootstrap`](./crates/tex-bootstrap): mini LaTeX bootstrap layer.
- [`crates/tex-aux`](./crates/tex-aux): semantic aux and bibliography scanning.
- [`crates/tex-bibtex`](./crates/tex-bibtex): bibliographies from `.aux`, `.bst` and
  `.bib` files, without the program BibTeX.
- [`crates/tex-index`](./crates/tex-index): indexes and glossaries without the
  program MakeIndex. The daemon does not call it yet.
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
- TeX Live with `kpsewhich` and Computer Modern TFM/PFB files for TeX-compatible
  internal text and math metrics. The renderer falls back to standard PDF fonts
  when those files are unavailable, with lower visual fidelity.
- Optional: Ghostscript for the raster tile renderers (`--tile-renderer gs-cli`
  or `gs-api`). By default the viewer shows the SVG pages without raster tiles.
- Optional: `pdftotext`, `pdfinfo`, and `pdftoppm` for PDF text, page-count,
  and first-page raster oracle checks.

## Quick Start

Install frontend dependencies:

```bash
pnpm -C web install
```

Build the frontend:

```bash
pnpm -C web build
```

Run the daemon against the bundled sample project:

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

### The TeX-compatible engine

```bash
cargo run --release -p latexd -- serve --root PROJECT --compiler-bin engine
```

The engine needs a TeX Live tree for the LaTeX kernel, classes, packages and
fonts, but no TeX program. It looks in the usual places; `TEXMFROOTS` names other
trees. The first start makes the LaTeX format, which takes a few seconds, and
keeps it in `~/.cache/latexd`. The engine makes BibTeX bibliographies itself.
Biber runs as an external program when the project needs it. An index program is not
run.

After an edit, the engine continues from the last page before it. A new edit stops
a build that is still running, and a document that does not end is stopped after
two minutes. A missing package, an error or an unfinished document gives a
diagnostic and a preview of the rest.

How the engine is compared with pdfTeX, the results and the known differences are
in [the decision record](./docs/adr-execution-core.md). The state of unfinished
parts, such as the XeTeX profile, is in [the engine notes](./docs/engine-notes/README.md).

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
