# @latexd/viewer-app

`@latexd/viewer-app` is the SvelteKit shell for the embedded `latexd` browser viewer.

## Responsibilities

- Mounts `@latexd/viewer-core` inside a SvelteKit route.
- Owns the latexd-specific HTTP and WebSocket transport adapter.
- Produces the static frontend build served by the Rust daemon.
- Keeps app-level assets and shell concerns separate from the reusable viewer runtime.

## Commands

```sh
pnpm -C ../../ dev
pnpm -C ../../ check
pnpm -C ../../ build
```

For local SvelteKit development, run `latexd` separately and point the dev proxy at it with
`LATEXD_DEV_ORIGIN` if you are not using `http://127.0.0.1:4380`.

## Included PDF pages

Import a project folder containing an explicit relative PDF path, for example
`\includepdf[pages={3,1,3}]{appendix.pdf}`. The browser supports one-based
page lists, duplicates, reversed ranges, open ranges and `last`. The default
selection is page one. Full-page images are centered on the output sheet
without adding another printed page number.

Only an executed inclusion triggers the PDFium worker import. The optional
WebAssembly file is about 5.3 MB before transport compression. The worker
loads code from the viewer origin and reads the PDF from the project in
memory. Deploy the worker chunks, WASM asset and both files in
`licenses/pdfium/` with the viewer. An offline installation that needs PDF
inclusions must cache these assets before disconnecting.

The preview and export use the same opaque 144 dpi page images. This loses
selectable text, vector detail, links and interactive forms from the embedded
PDF. Inline PDF graphics, encrypted documents requiring a password and the
full set of pdfpages layout options are outside this feature.

- PDF conversion per build is limited to 64 MiB of PDF inputs, 128 source sheets and 32
  million source pixels. All pages of each referenced PDF are decoded.
- Each raster is limited to 4096 pixels per side and 8 million pixels in all.
  The selected output may contain up to 128 sheets and 48 million pixels,
  including repeated pages.
- A worker retains up to 16 MiB of PNGs from the last preparation, keyed by
  source contents. On failure the viewer keeps the last successful revision
  and its download link.
