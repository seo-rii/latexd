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

The SvelteKit app proxies `/api`, `/artifacts`, and `/ws` to
`http://127.0.0.1:4380` by default. Override that with `LATEXD_DEV_ORIGIN`
when you need a different daemon origin.

## Build output

`pnpm build` produces the static viewer app under [`apps/viewer/build/`](./apps/viewer/build).
The build compiles the lightweight binding in `crates/latexd-wasm` and the
memfs compiler process in `crates/latexd-wasi`. Install Rust's
`wasm32-unknown-unknown` and `wasm32-wasip1` targets plus `wasm-pack` before
building locally.
The Rust daemon serves that output by default, or a custom directory via
`LATEXD_VIEWER_DIST`.

## Browser-only mode

The deployed [GitHub Pages viewer](https://seorii.page/latexd/) needs no `latexd`
daemon. It typesets with pdfTeX, XeTeX or LuaTeX, and with BibTeX, Biber and
Ghostscript, compiled for WebAssembly, in a worker. Packages and fonts of TeX Live arrive in packs when a
document first asks for them. The engine continues from a copy of its memory
before the edit, and only pages that look different are drawn again.
[`tex/README.md`](./tex/README.md) tells how it works and how to compile it.

Where that engine is not part of the build, and for documents that it cannot
build, the internal compiler of latexd runs as a WASI process on an isolated
in-memory `/workspace`. The page accepts project directories, supports several
source files, graphics, classes, and styles, and offers the PDF for download.
Other programs, such as those that `minted` or `gnuplottex` start, do not run there.

Run the browser-only integration test after a static build:

```sh
pnpm test:e2e:wasm
```
