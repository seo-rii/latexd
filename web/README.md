# latexd web workspace

This `pnpm` workspace contains the browser-side pieces for `latexd`.

## Packages

- [`apps/viewer/`](./apps/viewer): SvelteKit shell that mounts the viewer and owns the
  `latexd` HTTP/WebSocket adapter.
- [`packages/viewer-core/`](./packages/viewer-core): reusable vanilla TypeScript viewer
  runtime with injected transport.

## Common commands

```sh
pnpm install
pnpm build
pnpm test
pnpm check
pnpm clean
```

## Development flow

Start the Rust daemon separately, then run the frontend workspace in dev mode:

```sh
cargo run -p latexd -- serve --root fixtures/arxiv-basic --compiler-bin internal
pnpm dev
```

`--compiler-bin engine` selects the [TeX-compatible engine](../README.md#the-tex-compatible-engine).

The SvelteKit app proxies `/api`, `/artifacts`, and `/ws` to
`http://127.0.0.1:4380` by default. Override that with `LATEXD_DEV_ORIGIN`
when you need a different daemon origin.

## Build output

`pnpm build` produces the static viewer app under [`apps/viewer/build/`](./apps/viewer/build).
The build compiles the lightweight binding in `crates/latexd-wasm` and the
memfs compiler process in `crates/latexd-wasi`. Install Rust's
`wasm32-unknown-unknown` and `wasm32-wasip1` targets plus `wasm-pack` before
building locally.
The release profile strips symbol names from `latexd-wasi` before measuring
and publishing the module. Use a debug build for named Rust stack frames.
The Rust daemon serves that output by default, or a custom directory via
`LATEXD_VIEWER_DIST`.

## Browser-only mode

The deployed [GitHub Pages viewer](https://seorii.page/latexd/) falls back to a
local WASI compiler when no `latexd` daemon is available. Project directories
are mounted into an isolated in-memory `/workspace`; the WASI process runs the
same TeX VM, RenderEvent stream, Document IR builder, page builder, and PDF
writer as the native compiler. The browser UI accepts project directories,
supports multiple TeX/class/style/auxiliary sources, keeps binary graphics in
memfs, and exposes the generated PDF for download. External programs such as
Ghostscript, Poppler, and shell-escape commands remain native-only.

For project directories, the viewer uses a root-level `main.tex` when it
declares a document, starts the document body, or includes another file.
Otherwise it prefers a TeX file with a document class and a document body,
breaking ties by root location and then by path. A plain `main.tex` body
remains the default when no file has a document declaration or body marker.
In a multi-file project, **Compile from** sets the entry file while **LaTeX
file** selects the file being edited. Editing an included file keeps the
current entry.

The static build publishes a gzip copy of the WASI module under a filename
containing the original module's SHA-256. Browser-only HTML preloads that
asset. The app streams it through `DecompressionStream` into the browser's
WebAssembly compiler. The development server and browsers without streaming
decompression use the original `.wasm` file. Daemon mode starts no compiler
download unless it switches to browser mode.

One document shares a single module promise across workers, including edits
that interrupt startup. A replacement worker receives only the compiled
module. Files, WASI instances and VM memory are created again for every
request. A failed module load is retried on the next submission.

The Chromium starter test saves `wasi-startup.json` with request timing,
the `latexd:wasi-module` measure (from the app's fetch through compilation,
overlapping any preload), and the `latexd:wasi-preview-committed` mark
after the first successful DOM update. The latter measures time from
navigation and does not assert that the screen has painted.

An idle browser preview schedules compilation on the next task after the text
binding updates. Interrupted builds, IME composition and native writes retain
the 40 ms trailing delay and 200 ms deadline. The compiler still runs the
complete project in a fresh WASI instance on every submission.

A TeX error leaves the worker running for the next submission. An edit during
a build drops the result of that build. The worker survives if the build ends
within 300 ms of its start, and then compiles only the newest request. The
app stops the worker at that limit, or at the edit when the last answered
build took longer. A worker failure outside TeX, a timeout, an `AbortSignal`
and an edit before the compiled module arrives always replace the worker.

The viewer opts into immutable page reuse. For up to 4,194,304 UTF-16 code
units across the serialized pages, the worker sends each validated display
list as JSON. The viewer keeps one revision and reuses a page only when its
entire JSON matches at the same index, including source locations. It checks
glyph coverage and paths again before reusing prepared SVG operations.
Larger outputs use structured cloning. The standalone compile APIs return
independent objects on every call.

Run the browser-only integration test after a static build. Install Poppler's
`pdfinfo` and `pdftoppm` on the test host for the visual checks. The deployed
viewer does not need Poppler.

```sh
pnpm test:e2e:wasm
```

The visual test downloads the current PDF and captures the corresponding
inline SVG pages in Chromium. It checks math superscript placement, table
rules, overlapping SVG colors, link annotations and four page boxes. Inspect
`preview.pdf`, `page-*-svg.png`, `page-*-pdf.png` and `ink-coverage.json` in
the Playwright output or the CI artifact `wasi-preview-pdf` to investigate a
failure. The comparison uses a white background and a two-pixel tolerance. A
second test applies it to PNG and SVG images with `angle`, `trim` and
`viewport`.

The viewer can also compile with the TeX-compatible engine, as an
[experiment](./apps/viewer/README.md#tex-engine-in-the-browser-experiment) that needs files of
a TeX installation.

## Edit-to-visible measurements

The Chromium smoke tests measure one edit by default. To collect a longer
trace, build the workspace, install Playwright Chromium and run either command
from `web/` with the test server ports free.

```sh
LATEXD_LATENCY_EDITS=20 pnpm test:e2e
LATEXD_LATENCY_EDITS=20 pnpm test:e2e:wasm
```

Both modes load the multi-page `arxiv-basic` project and edit the same
first paragraph in a 1440 × 1000 viewport. The WASI suite separately tests
the starter document and failure recovery. Project loading is outside the
timed interval. Each run waits for the previous paint before submitting
the next edit. Choose between 1 and 100 edits. Each accepted edit needs a
newer matching revision and
a newly introduced page ID in the viewport. Moving a previously displayed
page does not qualify. The test fails on any excluded edit.

Each run writes `apps/viewer/test-results/<test>/edit-to-visible.json` and
attaches it to the Playwright result. Save the trace before running the other
suite, since Playwright cleans the output directory. The trace contains
per-edit submission, commit and visibility durations, nearest-rank p50/p95
and exclusion counts. Check that the two `workload` objects match before
comparing timings. They record the fixture, LF-normalized input hash, edit
count and viewport. The trace omits source text. In the app,
`window.latexdPreviewLatency()` returns the latest 100 accepted edits.

The end timestamp is a browser paint opportunity after two animation frames
with a visible decoded preview image or inline SVG. This excludes PDF plug-ins
and does not measure physical screen presentation. Report the build profile
and renderer with any timings. CI uses a debug daemon and release WASI module.
The short fixture does not establish representative paper latency.
