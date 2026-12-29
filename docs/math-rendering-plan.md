# Native Math Rendering And Browser Delivery Plan

This document is the execution plan for replacing the current string-oriented
math preview with a TeX-executed math model and for making that output visible
in the browser. It also separates browser delivery, font resolution, math
execution, math layout, and incremental compilation so progress in one layer is
not mistaken for correctness in another.

This plan supersedes the "common readable math subset" target in
[`real-rendering-plan.md`](./real-rendering-plan.md). Readable normalized text
remains useful for search, accessibility, diagnostics, and fallback, but it is
not a layout input and is not evidence of TeX-compatible math rendering.

VM-owned math depends on
[`vm-semantic-foundation-plan.md`](./vm-semantic-foundation-plan.md). In
particular, Eqtb/SaveStack, streaming tokenization, full macro parameter text,
and execution-generated semantic events must exist before `MathList` becomes an
authoritative artifact. This plan does not bypass that dependency with another
raw-source parser.

## Verified Baseline

As of 2026-08-09 (`5105e89` plus the `P0.3a` working tree), the repository has
four independent gaps. “Implemented slice” and “phase exit” are kept separate.

| Layer | Current path | Observable failure |
| --- | --- | --- |
| Browser preview | compiler pages render directly; supported bundled Type1 runs use positioned SVG paths | unresolved styles still use diagnosed CSS fallback and umbrella visual/differential gates remain |
| Math execution | source delimiters are scanned before VM execution and mostly become strings | expansion, catcodes, mathcodes, families, and local recovery are lost |
| Fonts and metrics | ten classic faces are hermetic and expose exact used-glyph outlines, but TFM data is partial | missing height/depth/italic/extensible/math parameters, encoding, and VF semantics block authoritative math layout |
| Browser incrementality | each request instantiates a new WASI instance and VM | edits are full semantic re-executions despite module-byte reuse |

P0.1 closed the synthetic-page baseline gap on 2026-08-01. Browser-only builds display
the generated `output.pdf` through an iframe using the same Blob URL as the
download action, and the synthetic extracted-text page path has been removed.
Explicit TeX errors fail the browser build while preserving the last successful
PDF. P0.2 is complete and the first direct display-list rendering slice is in
place. P0.3a now implements positioned bundled Type1 outlines; broader browser
visual fidelity remains the active umbrella P0.3 work.

This means browser delivery is the first validation blocker, but it is not the
root cause of incorrect PDF math. The downloaded PDF and native/WASI display
lists remain the authoritative probes for the font, execution, and layout
layers.

## Compatibility Contract

"All LaTeX math" must be defined by explicit engine profiles rather than by an
unbounded list of package command names.

### Classic Math Profile

The first compatibility target is:

- TeX82/e-TeX math primitives;
- LaTeX2e math behavior implemented through those primitives;
- `amsmath` and `mathtools` core formula and alignment surfaces;
- classic TFM/VF math families and Type 1 output;
- pdfTeX-compatible formula geometry for supported fonts.

Pure macro packages should work through normal expansion once the required
primitives and box operations exist. A package is not marked supported merely
because a shim accepts or deletes its commands.

### Unicode Math Profile

The second compatibility target is:

- Unicode math character input;
- OpenType MATH constants, variants, assemblies, and math kerns;
- XeTeX/LuaTeX-style family and alphabet selection where the behavior is
  representable without engine-specific native extensions;
- `unicode-math` compatibility tracked by a dedicated capability matrix.

OpenType MATH is a font metric substrate, not a replacement for TeX math-list
execution or layout.

### Extension Profile

Engine-native extensions such as `\directlua`, shell escape, and drawing
systems such as TikZ are separate capabilities. They require an external tool,
plugin, prepared asset, or explicit diagnostic. They are not counted as native
math-layout support.

### Dual Output Policy

The project keeps two honest output modes during migration:

- **Fast Preview:** the internal VM, math model, layout, and display-list path;
- **Final TeX Output:** a pinned external pdfTeX/XeTeX/LuaTeX/Tectonic path.

The external path is the correctness oracle and package-compatibility fallback.
It must not be silently labeled as an incremental internal render.

## Architectural Invariants

```text
TeX tokens + macro/catcode/register state
  -> tex-vm math-mode execution
  -> MathFormula / MathList
  -> RenderEvent
  -> SemanticDocumentIr
  -> tex-math-layout
  -> MathBoxTree
  -> LayoutIr paragraph/page nodes
  -> PageDisplayList
  -> PDF / SVG / browser renderer

MathFormula
  -> Presentation MathML / speech / PDF ActualText
```

The following rules are non-negotiable:

- `tex-vm` decides what TeX execution produced.
- The VM may build `MathList`, because it is TeX execution state, but it must
  not build or mutate Document IR.
- `tex-layout` must not reparse raw math source on the authoritative path.
- Inline and display math use the same execution model and layout engine.
- `normalized_text` is never a math-layout input.
- Math layout uses TeX scaled integers; conversion to floating-point happens
  only at the renderer-facing boundary.
- Renderer backends draw positioned glyphs and rules. They do not choose math
  classes, spacing, styles, line breaks, delimiter sizes, or limits placement.
- Unsupported material degrades locally. One unknown command must not flatten
  or discard the rest of a formula.
- Native and WASI builds use the same model, metrics, and layout code.

## Model Ownership

Add a dependency-light `tex-math-model` crate once the first model patch lands.
It must not depend on `tex-vm`, `tex-layout`, `tex-fonts`, or renderer crates.

To avoid a dependency cycle with `tex-render-model`, math nodes carry compact
`MathSourceId` values. The containing render event owns the table that maps
those IDs to `SourceProvenance`.

```text
tex-math-model
  -> serde and scalar/hash helpers only

tex-render-model
  -> tex-math-model
  -> owns MathEvent provenance and diagnostics

tex-vm
  -> tex-math-model
  -> emits MathEvent through tex-render-model

tex-layout
  -> tex-math-model
  -> tex-fonts
  -> emits MathBoxTree, LayoutIr, and PageDisplayList
```

The initial execution model is:

```rust
pub struct MathFormula {
    pub schema_version: u32,
    pub mode: MathMode,
    pub list: MathList,
}

pub struct MathList {
    pub items: Vec<MathItem>,
}

pub enum MathItem {
    Noad(MathNoad),
    Fraction(MathFraction),
    Radical(MathRadical),
    Accent(MathAccent),
    OverUnder(MathOverUnder),
    Fence(MathFence),
    Choice(MathChoice),
    Style(MathStyle),
    Glue(MathGlue),
    Kern(Scaled),
    Penalty(i32),
    Rule(MathRule),
    Box(MathExecutionBox),
    Alignment(MathAlignment),
    Error(MathError),
}

pub struct MathNoad {
    pub class: MathClass,
    pub nucleus: MathField,
    pub superscript: Option<MathField>,
    pub subscript: Option<MathField>,
    pub limits: LimitsMode,
    pub source: MathSourceId,
}

pub enum MathClass {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
    Inner,
}

pub enum MathField {
    Empty,
    Character(MathCharacter),
    SubList(MathList),
    Box(MathExecutionBox),
}

pub struct MathCharacter {
    pub class: MathClass,
    pub family: MathFamilyId,
    pub code: MathCharacterCode,
    pub source: MathSourceId,
}

pub enum MathCharacterCode {
    LegacySlot(u8),
    Unicode(u32),
}

pub enum MathStyle {
    Display,
    DisplayCramped,
    Text,
    TextCramped,
    Script,
    ScriptCramped,
    ScriptScript,
    ScriptScriptCramped,
}
```

`MathExecutionBox` is an unpositioned TeX box produced by execution. It is not a
renderer box and must not contain `f32` page coordinates.

The renderer-facing result is a separate tree:

```rust
pub struct MathBox {
    pub width: Scaled,
    pub height: Scaled,
    pub depth: Scaled,
    pub axis: Scaled,
    pub italic_correction: Scaled,
    pub children: Vec<PositionedMathChild>,
    pub source: MathSourceId,
}
```

## Work Graph

Browser delivery is the first visual validation gate, but VM semantic
foundations are the correctness gate for math execution. The two proceed in
parallel where file ownership permits.

```text
P0 actual browser output -> native/WASI presentation parity
P1 classic font substrate -> native/WASI font parity

VM V3 Eqtb/SaveStack
  -> V4 streaming Mouth
  -> V5 macro/prefix model
  -> V6 execution SemanticSink
  -> P2 MathList

P1 font metrics + P2 MathList + VM V8 LayoutIr
  -> P3 TeX math layout
  -> P4 LaTeX/AMS math
  -> P5 Unicode math

P0 -> I1 worker isolation
VM V7 continuation snapshot -> I2 persistent session -> I3 stable-tail replay
```

## P0: Actual Browser Output

### P0.1 PDF Bootstrap (Complete)

Use the existing `output.pdf` as the first real browser preview through PDF.js
or an iframe fallback. Preserve the download action, but do not use
`extracted_text` as visible page content.

The TDD browser test now verifies:

- a successful WASI build displays the PDF result;
- the preview and download action reference the same generated PDF;
- the preview payload has a PDF header;
- fake `wasi-page-*` elements do not exist;
- a successful edit replaces the PDF Blob URL;
- a failed build preserves the last good PDF.

Completed exit criteria:

- downloaded PDF and browser preview consume the same artifact;
- visible page content no longer comes from `extracted_text`;
- explicit VM errors are distinguishable from recoverable diagnostics;
- preview failures can be classified separately from PDF-generation failures.

Compiler-owned page-count/geometry validation is part of P0.2. Formula, table,
and figure visual fixtures remain P0.3 acceptance gates, where the browser can
inspect rendered page artifacts instead of relying on the host PDF viewer.

### P0.2 Page Artifact Protocol (Complete)

WASI builds now write `/workspace/pages.json` and
`/workspace/build-meta.json`. The version 1 one-shot schema contains all pages
and marks each page as changed; the later session implementation will populate
the same changed, reused, and removed fields incrementally.

```rust
pub struct BrowserPagesArtifact {
    pub schema_version: u32,
    pub revision: u64,
    pub pages: Vec<PageDisplayList>,
    pub changed_page_ids: Vec<PageId>,
    pub removed_page_ids: Vec<PageId>,
    pub assets: Vec<BrowserAssetManifestEntry>,
}

pub struct BrowserBuildMetadata {
    pub schema_version: u32,
    pub revision: u64,
    pub compile_mode: BrowserCompileMode,
    pub event_count: u64,
    pub diagnostic_count: u64,
    pub pages: BrowserPageStats,
}
```

Page ID, order, size, content hash, source spans, and changed/removed state come
from the compiler. The browser must not synthesize them.

The browser rejects unsupported schemas, stale revisions, duplicate or empty
page identities, invalid geometry, inconsistent page counts, and invalid
changed/removed sets before replacing its last-good state. The E2E test verifies
revision and page-identity replacement after a successful edit and retention
after an explicit TeX error.

Image operations contribute their `asset_ref`, format, and content hash to an
explicit deduplicated manifest. The current paths resolve against the project
memfs; P0.3 must consume this manifest rather than perform native filesystem
discovery.

### P0.3 Display-List Browser Renderer (In Progress; P0.3a Implemented)

After the PDF bootstrap is stable, render `PageDisplayList` pages directly to
Canvas or SVG. Replace only changed page nodes, preserve scroll/zoom/source
selection, and retain PDF.js as a diagnostic and final-output comparison mode.

The browser renderer consumes positioned glyph IDs and the same bundled outline
fonts used by PDF output. CSS text is allowed only as a diagnosed fallback;
otherwise browser shaping and font substitution would invalidate native/WASI
geometry parity.

The first renderer slice landed on 2026-08-01:

- each compiler page is an SVG view box keyed by its stable `page_id`;
- `Save`, `Restore`, and `ClipRect` are lowered to per-operation clip state;
- text runs, rules, image boxes, link annotations, and named destinations have
  direct SVG representations;
- unsupported image payloads and unbalanced graphics state remain visible as
  local fallbacks or diagnostics instead of deleting the page;
- Fast preview and PDF output are explicit modes backed by the same build;
- every CSS-shaped text run is counted and marked as a fallback.
- PNG, JPEG, and SVG manifest entries resolve from browser memfs to
  lifecycle-safe Blob URLs; missing, unsafe, PDF, EPS, and unknown assets remain
  explicit diagnostics or page-local fallbacks.
- file-backed text, image, and blocked-link operations expose keyboard-accessible
  source targets; hover reports the compiler path/line/column and activation
  selects the exact textarea range;
- compiler UTF-8 byte spans are converted only at valid code-point boundaries to
  JavaScript UTF-16 indices, and selection resolves against the last successful
  build's source snapshot so a failed edit cannot silently retarget old pages.
- Fast Preview exposes 50–200% zoom in 10% steps without changing display-list
  coordinates or PDF output;
- page IDs retain their DOM nodes across moves. When the page count is stable,
  an in-place edit can reuse a vacated node at its own position. The renderer
  always takes paint and source spans from the new artifact. Chromium checks
  updated source selection, middle-page text and the tail page's scroll offset.

The renderer-neutral positioned-glyph contract is also in place. A resolved
text run carries one `ResolvedFontRef` containing the stable face ID,
PostScript name, glyph-ID interpretation, and a BLAKE3 identity derived from
the exact metric and outline bytes. Its glyph array contains glyph IDs,
advances, and run-relative positions, while UTF-8 clusters preserve the
logical-text mapping. Native and WASI layout fill this data from `tex-fonts`;
the resolved font content hash plus glyph geometry participates in the page
content hash.

The first hermetic font slice is complete. `tex-fonts` embeds unmodified
Computer Modern TFM and Type 1 files for `cmr10/7/5`, `cmmi10/7/5`,
`cmsy10/7/5`, and `cmex10`. The default resolver checks this bundle first in
both native and WASI builds, then permits Kpathsea discovery only as a native
fallback for faces outside the bundle. The checked-in manifest records source
archive and per-file SHA-256 values; the AMS Type 1 files retain OFL-1.1 and
the TFM files retain the Knuth License instead of being relicensed as MIT.
Hermetic tests verify every bundled payload against the manifest, and the WASI
browser E2E gate verifies that a `cmr10` content hash and positioned glyphs
reach the page artifact.

The `P0.3a` positioned Type1 outline sub-slice landed in `2c2b2db` and its
focused verification is green:

- browser schema v2 carries `BrowserFontAsset` entries with normalized,
  renderer-neutral glyph commands for used bundled glyphs only;
- outline extraction is restricted to the ten hermetic bundled faces, applies
  the PFB FontMatrix, rejects non-finite or over-budget command streams, and
  deterministically deduplicates face/glyph identities;
- whitespace is an explicit known-empty glyph only when the positioned run's
  logical cluster is whitespace. A numeric Type1 slot is not globally erased;
- the viewer uses positioned SVG paths only when face ID, PostScript name,
  glyph-ID kind, content hash, and complete glyph coverage match. Otherwise the
  whole run remains an explicit CSS fallback;
- WASI PDF generation selects the same bundled TeX-font path instead of the PDF
  core-font path. The browser E2E fetches that actual PDF and requires `%PDF-`,
  `/BaseFont /CMR10`, and `/FontFile` markers.

`8cbea9d` makes `build:wasi` check committed raw/gzip/Brotli ceilings and
record the artifact SHA-256 without running a timing probe. `pnpm -C web
report:wasi-cost` reproduces those sizes and explicitly adds five fresh-process
Node/V8 byte-buffer `WebAssembly.compile` samples. On 2026-08-10, Linux x64
with Node v24.1.0 measured 4,552,875 raw bytes, 1,561,448 gzip bytes, and
1,191,757 Brotli bytes for SHA-256
`4e684b3f07b3ab6d4f537b7ea756a034915cb1277a5bf2130300a330d194a3b3`.
Three timing runs produced medians of 44.8 ms, 51.7 ms, and 76.8 ms; the last
run also contained a 2,372.9 ms outlier under host load.
The size ceilings allow approximately 6% growth. The timing probe has bounded
input/process counts and per-child timeouts, but remains environment-specific
evidence rather than a hard build gate. It does not measure browser fetch,
decompression, `compileStreaming`, instantiation, WASI import wiring, or
`_start`. A same-environment `5105e89` comparison remains open, so this
current-tree measurement alone does not attribute dependency cost.

`P0.3a` does not close the umbrella `P0.3` phase. Unresolved bold/style faces
remain honestly counted CSS fallbacks, and broader visual/differential,
accessibility, and cost evidence remains below.

For pushed commit `1bbd8c8`, the external component diff, licensed smoke
corpus, renderer benchmark, Web build/tests, and browser WASM E2E are green.
The long-running Rust workspace job is still pending at this snapshot and is
not reported as green early.

Remaining P0.3 work:

- close `P0.3a` with the pushed Rust workspace result and a same-environment
  pre-outline WASM cost comparison;
- record browser fetch/decompression/compile/instantiate/WASI-start timing;
  the Node byte-buffer compile sample is not a browser startup gate;
- preserve accessible naming and source navigation for path-backed logical text;
  decide copy/find sidecar requirements separately without letting host text
  determine geometry;
- make native/WASI display-list parity a gate before removing each remaining
  diagnosed CSS fallback;
- broaden visual coverage beyond the four-page Chromium/PDF regression below.

The [browser comparison](../web/apps/viewer/test/preview-pdf.ts) checks a
display formula, ruled table, SVG illustration and external link on separate
pages from one build. It compares page dimensions and visible ink in both
directions with a two-pixel tolerance, then checks the circle and background
colors separately. This exposed an SVG export bug where the PDF painted a
rounded rectangle over a later circle. Vector scenes now keep drawing order
across primitive types and referenced children. Materialized graphic hash
version 3 prevents reuse of scenes prepared with the old grouping.

The browser-to-PDF comparison checks two outputs of the same compiler.
The separate `latexd-tests` component suite compares native output with
pdfLaTeX. Neither result establishes general TeX math or font compatibility.

## P1: Font And Metric Substrate

The first common resolver slice is implemented as:

```rust
pub trait FontResolver {
    fn resolve_tfm(&self, stem: &str) -> Option<FontData>;
    fn resolve_type1(&self, stem: &str) -> Option<FontData>;
}
```

Virtual-font and encoding lookups remain planned extensions; they are not
represented by placeholder methods in the current API.

This is a partial P1 substrate, not the P1 exit. Current `TfmMetrics` retains
widths, lig/kern programs, kerns, and space. Full height, depth, italic
correction, extensible recipes, TeX math parameters, encoding behavior, and VF
support remain required before authoritative TeX math layout.

Implement:

- `BundledFontResolver` for the deterministic native/WASI baseline;
- `KpathseaFontResolver` as a validated native-only fallback;
- a versioned, hashed, license-audited font manifest;
- bundle-first resolution in both environments.

`PageDisplayList` already has the consumer-side seam for this work:
`PositionedTextRun::resolved_font`, positioned glyphs, and UTF-8 text clusters.
The resolved binary/content hash is now part of `ResolvedFontRef` and the page
content hash; a face name alone is not sufficient to prove renderer parity.

The first classic bundle includes `cmr10/7/5`, `cmmi10/7/5`,
`cmsy10/7/5`, and `cmex10` TFM and Type 1 data. `cmsy` is available through
the resolver but is deliberately not selected by the current Unicode-string
symbol fallback: structured MathList family/slot mapping must become
authoritative first. Encoding and virtual-font support remain follow-up work.

The TFM/VF layer must preserve:

- width, height, depth, and italic correction;
- ligature/kern programs;
- next-larger links and extensible recipes;
- font dimensions and math parameters;
- virtual-font packet mappings;
- text, script, and scriptscript family selection.

Required math parameters include numerator/denominator shifts, superscript and
subscript shifts/drops, delimiter sizes, axis height, default rule thickness,
and large-operator spacing.

Exit criteria:

- the classic math atlas has no unexpected missing glyphs;
- native and WASI resolve the same faces and metrics from the test bundle;
- missing/fallback faces produce structured diagnostics;
- layout code no longer invents fixed percentages when a TeX metric exists.

## P2: VM-Owned Math Execution

Replace source pre-scanning with a demand-driven math-mode builder inside
`tex-vm`.

Prerequisites:

- Eqtb and SaveStack own catcode, mathcode, delcode, register, and font state;
- the production VM uses a streaming Mouth;
- macros preserve full parameter text and expansion provenance;
- VM nest state distinguishes horizontal, vertical, and math modes;
- inline/display boundaries are emitted through the VM-owned SemanticSink;
- whole-source scanner events are recovery/debug data, not production input.

The first execution slice covers:

- `$`, `$$`, `\(`, `\)`, `\[`, and `\]`;
- grouping, expansion, conditionals, and active characters in math mode;
- `\mathcode`, `\delcode`, `\fam`, math-family assignments, `\mathchar`,
  `\mathchardef`, `\mathaccent`, `\radical`, and `\delimiter`;
- `^`, `_`, primes, `\limits`, `\nolimits`, and `\displaylimits`;
- `\mathchoice`, styles, `\nonscript`, `\mathsurround`, `\mkern`, `\mskip`,
  thin/medium/thick math glue, and penalties;
- `\over`, `\atop`, `\above`, and their delimiter forms;
- radicals, accents, fences, `\vcenter`, boxes, and rules;
- `\delimiterfactor`, `\delimitershortfall`, `\nulldelimiterspace`,
  `\scriptspace`, and math-font state needed by layout;
- local error nodes and balanced recovery.

Tests are written in this order:

1. macro-expanded and literal formulas produce equivalent `MathList` goldens;
2. catcode/mathcode/family assignments change the resulting nodes;
3. inline and display use the same nodes with only mode/style differences;
4. one unsupported command preserves the valid prefix and suffix;
5. source provenance identifies invocation, argument, and generated nodes;
6. snapshot/replay at formula boundaries is byte-stable.

The first checkpoint policy only permits new checkpoints outside an open math
builder. Serializing an in-progress builder is a later optimization, not a
first-slice correctness requirement.

Exit criteria:

- migrated math never depends on `parse_display_math_structure()`;
- `normalized_text` is used only as derived text;
- unsupported commands create one local diagnostic and one local error node;
- inline and display formulas share one model and one execution path.

## P3: TeX Math List-To-Box Layout

Implement the classic `mlist_to_hlist` behavior as a renderer-neutral,
fixed-point transformation.

Prerequisite: the VM foundation plan's renderer-neutral `LayoutIr` boundary is
available so math boxes enter paragraph/page layout without bypassing the
common hlist/vlist model.

The first pass:

- recursively lays out nuclei and sublists;
- resolves style transitions and cramped styles;
- reclassifies invalid binary operators as ordinary atoms;
- lays out scripts, fractions, operators, radicals, accents, and fences;
- computes maximum height/depth and math-axis relationships.

The second pass:

- inserts the full class-to-class math spacing table;
- suppresses style-dependent glue where TeX does;
- inserts penalties where required;
- emits positioned glyphs, rules, kerns, and nested boxes.

Construct order:

1. atom classes, binary demotion, and spacing;
2. eight styles and script placement;
3. fractions and ruleless fractions;
4. operators and side/limit scripts;
5. radicals and accents;
6. fixed and extensible delimiters;
7. choices, explicit glue/kern, boxes, and local errors.

Exit criteria:

- every construct has `MathList`, box geometry, and draw-op goldens;
- classic atlas formula crops pass registered IoU >= 0.90;
- baseline, axis, rule thickness, and relative child positions also pass
  numeric tolerances;
- inline and display output differ only where TeX style rules require it.

## P4: LaTeX And AMS Formula Structures

Build `array`, `matrix`, `cases`, `aligned`, `gathered`, `split`, `align`, and
equation tags on a shared alignment/box model. Do not flatten rows into
semicolon-delimited text.

Track package compatibility by behavior:

- parsed and laid out;
- macro-compatible through implemented primitives;
- external/final-output only;
- locally degraded with diagnostic;
- unsupported.

`amsmath`, `mathtools`, `amssymb`, `bm`, and common scientific packages receive
separate capability rows. Loading a package without executing its visible
behavior does not advance the row.

## P5: Unicode And OpenType MATH

Add a renderer-neutral OpenType math metrics adapter with:

- MATH constants;
- italic correction and top-accent attachment;
- four-corner math kerns;
- glyph variants and assemblies;
- script-style alternates;
- logical text, glyph ID, and cluster mapping.

Text embedded in math uses the common shaping adapter. Math layout remains in
`tex-math-layout`; Skia or another backend must not become the canonical line
breaker or formula layout engine.

## Incremental Lane

Worker isolation starts after P0 and can proceed in parallel. A persistent
semantic session does not begin until continuation snapshot equivalence from
the VM foundation plan is green.

### I0 Revision Correctness — Review Follow-up (2026-09-08)

The September 7 technical review's F01–F05/F11 take priority over expanding
compatibility commands. The first implementation slice establishes these contracts:

- Reused PDF/SVG URLs inherit their actual owner from persisted page metadata.
  Missing artifacts trigger regeneration. Recent eight revision manifests keep
  referenced owner directories alive; unreferenced owners can be collected.
- Viewer build notifications and displayed-preview responses use separate existing
  revision fields. Last-good tiles and source interactions work during pending or
  failed builds. The native viewer matches page selections by emitted labels
  and source lines across edits and reconnects. Surviving IDs and explicit
  replacements provide fallbacks. Mounted updates preserve the selected
  page's local viewport offset.
- The native daemon copies project-local inputs into a private `ProjectRevision`.
  Hashes describe captured bytes; inputs are never re-hashed at completion to
  claim those later bytes were compiled. Namespace creation/deletion conservatively
  invalidates the build, including previously absent packages and graphics.
- Superseded builds do not commit a preview. The compiler's reuse baseline is the
  last published revision, matching the dirty-input cache. Recovery across an
  unpublished or failed revision uses a clean build until replay rollback is
  proven equivalent. Internal `sources.json`
  retains its full continuation metadata; external output receives captured source
  text. The latest-PDF endpoint serves the applied immutable revision artifact.
- Tile manifests, URLs, PNG endpoints, prewarming and raster caches share a
  canonical scale bucket and tile size. Invalid/nonfinite inputs and excessive
  page pixels or manifest tile counts are rejected. The existing API expresses
  pixel density through scale and does not yet have a separate DPR parameter.

These changes do not close the entire incremental lane. Snapshot acquisition
currently copies the local project on each build; it is not an atomic filesystem
transaction or a frozen system package/font tree. Recorded absolute live-project
inputs are rejected, and custom compilers must honor the supplied snapshot root.
Resolver-level negative readsets and engine environment identity remain open.
The [page hints](./hmr-protocol.md#keeping-the-selected-page-across-edits)
come from display-list operations in internal previews and captured source
lines in matching external SyncTeX traces. Repeated content and complete
rewrites can leave no unique match. The regressions are described in
[`testing-strategy.md`](./testing-strategy.md#revision-correctness-regressions).

The follow-up now adds an atomic `PreviewCommitted` transaction with explicit
base/new revisions, actual state resynchronization on base mismatch/reconnect,
a durable last-published manifest and monotonically reserved build revisions.
Client preview leases and queued/in-flight renderer/export jobs pin GC roots;
the mark/sweep gate prevents a new lease from racing deletion.

`build-meta.json.trace` records VM dispatches, VM runs, external processes,
phase times and output reuse separately. Unknown skipped execution stays `null`.
Renderer counters record backend calls and actual rasterized pixels. A bounded
full-page raster cache shares one rendering across separately requested tiles.
The seeded mutation harness compares the incremental path against independent
clean builds and retains exact paint, aux and interaction mismatches.

The internal/external page-preview boundary is shared: external PDFs retain their
native content/resources in extracted page artifacts. The live internal driver
writes page artifacts and a deferred whole-PDF recipe; CLI/oracle calls retain
eager diagnostic exports. Download requests merge the immutable pages, including
named link destinations, under an export job pin. This does not make an external
TeX process incrementally executable.

The native `with_preview_artifacts()` policy performs no durable VM checkpoint
loading, shipout recapture, or
checkpoint-bundle serialization. It still reuses immutable PDF/SVG pages from
the exact applied preview manifest, including after failed or unpublished
revisions, while regenerating current aux and interaction data. A per-revision
policy marker prevents a later eager call from falling through to an older
checkpoint whose inputs predate the applied preview. The default driver keeps
the eager checkpoint path for CLI/oracle research. The captured native daemon
now retains one compatible preamble across consecutive published revisions.
The September latency measurements below predate this in-memory session.

This policy follows measured work, rather than a page-cache hit count: across
937 successful edits in the 1,000-edit eager run, checkpoint selection,
recapture, and persistence consumed an aggregate 521.568 seconds, versus
24.253 seconds in primary execution/aux and under six seconds in debug/full-PDF
export. The live-policy tests require exact clean output, current source/aux
data, artifact reuse across 20 revisions, cache-miss recovery, and safe
eager/live mode transitions. The testing strategy records the separate short
release measurement; it does not claim a general latency target.

That short release run compared 20 live/eager-clean pairs with identical output:
compiler p50/p95 were 27.319/40.687 ms live versus 782.983/986.121 ms eager, while
the first live build took 643.256 ms. Primary execution/aux totals stayed close
(444.301 versus 466.150 ms); the existing checkpoint/state-storage phase dropped
from 16,014.535 to 28.178 ms. In live mode that phase contains source, aux, and
page metadata writes only: checkpoint persistence was never attempted. This
supports the bounded policy on the small shared-runner fixture, not arbitrary
document speed or browser edit-to-visible targets. Detailed raw evidence is
linked from the testing strategy.

Two selected real CC0 papers now pass four live/independent-clean production
output comparisons as well. Their 15- and 10-page live builds took
2.452/5.469 seconds initially and 1.925/5.036 seconds for explicit same-source
driver requests, versus 18.839/13.046 seconds for eager clean builds. These are
single compiler samples on a shared runner, not edit-to-visible measurements.
All second-request pages reuse their artifact owners, but both live requests
dispatch the same semantic work. Checkpoint maintenance is removed; execution
and layout remain substantial. The representative-paper latency gate is open.

In-memory checkpoint event prefixes now share an immutable segment and cursor.
The durable checkpoint bundle stores compatible shared event prefixes once
and reconstructs them on load. The shipout capture budget remains in place.
VM state copies and proven tail state convergence are still separate work.

Complete the engine-profile decision and mutation equivalence gates before
widening the semantic execution surface. No 90% arXiv coverage, 250 ms latency,
or mature-engine checkpoint compatibility is claimed by these infrastructure
changes.

The native-core comparison now has a bounded
[pdfTeX preamble format experiment](./adr-native-pdftex-preamble-checkpoint.md):
16 positive controlled fixtures preserve exact text, all-page pixels, and aux;
four boundary probes expose group, stream, and effect limits. A changed-input
witness shows stale output unless the preamble readset is invalidated. These are
20 fixtures, plus six real-paper preamble-only attempts in TeX Live 2022.
The subsequent 22-document evaluation obtained seven native clean PDFs.
Only one was a research paper. A KOMA-Script example matched page count
after restore but differed in text, pixels and file effects. The current
decision keeps native format restore experimental and uses clean pdfTeX for
reference output.

### Review Acceptance Status

The implementation and a passing gate are distinct. The September review's
multi-stage plan remains open where the following evidence is still missing:

| Review area | Implemented boundary | Remaining exit condition |
| --- | --- | --- |
| Phase 0: revision/artifact correctness | Captured inputs, in-project symlink target and rebinding checks, publication and GC guards, internal label/source anchors, external SyncTeX source anchors and stream read tracking | Complete resolver readsets and a frozen external execution environment |
| Phase 1: common result and measurement | Native PDF page adapter, deferred export, execution and raster counters, matched Chromium edits on the same multi-page fixture in both modes | Representative latency measurements on a frozen profile and corpus |
| Phase 2: execution core selection | 22 full-document probes, seven observed clean native PDFs, six fully matching restores and one divergent restore. New probes check the recorded format and its digest on each restore pass, output freshness, page coverage and file effects | 20–30 representative successful document pairs, continuation hooks, frozen package/font environment and final engine decision |
| Phase 3: execution/shipout authority | Executed label anchors, actual display-page authority for aux page numbers, document-start hooks, package layout requests and section/equation steps | Eliminate authoritative source scanning and execute selected real kernel/class/packages |
| Phase 4: safe prefix reuse | Shared event segments in memory and on disk, guarded in-memory preambles, measured skipped dispatches and hook replay across included-file edits | Broader VM state sharing and verified continuation boundaries |
| Phase 5: convergence | Clean/incremental mutation oracle and reuse of the converged aux layout | General tail-state, aux and dependency equivalence with measured tail skipping |
| Phase 6: rendering locality | Bounded raster and tile caches, clipped oversized misses, measured backend pixels, reuse across moved pages and local reuse on eligible partially repainted internal pages | Broader transform and paint coverage and direct display-list rendering |
| Phase 7: compatibility/operations | Worker isolation/cancellation, reuse of identical decoded pages and prepared glyph runs, bounded corpus extraction, revision-checked shard aggregation and restart recovery | Persistent library session, deployment isolation, representative holdout fidelity and latency gates |

The table describes the default path. The opt-in [TeX-compatible
engine](./adr-execution-core.md) meets the exit conditions of phases 2, 3 and 5 for
classic pdfTeX documents on the pinned corpus: 88 papers equal pdfTeX, the real kernel,
classes and packages run without a scanner, and the end of the document is reused after
a comparison of the whole state. For phase 7 it has a persistent library session in the
daemon and in the browser. Phase 0 and the holdout of phase 7 stay open for both paths.

For an executed `\includepdf` with an explicit project PDF path the WASI
worker now obtains the requested source paths from the VM, prepares local
bitmaps and compiles the final page artifact. Browser and native compilation
share page selection. Included sheets suppress generated folios. A bounded
content cache survives edits in the same worker, while each VM run is fresh.
The pinned 1412.6980v9 check compares every preview and download page against
the corresponding sheet of the embedded source PDF, including a range edit.
Keep those scores separate from general TeX typesetting and prose-edit latency.

Checkpoint epoch 10 records pending document-start hooks in the macro table.
An executed boundary consumes even an empty hook. This preserves late
registrations in plain VM snapshots that carry no render-event capture state.
The JHEP3 preview shim uses this boundary for its title, authors and abstract.
Its default A4 text block uses the driver's default sheet unless a paper size
is selected. Explicit paper choices affect both layout and the output sheet.
The shim covers a subset of class behavior.

Epoch 11 invalidates preambles without the built-in article counter registers.
Native and browser paths now step section and equation counters at executed,
unstarred boundaries. Explicit steps and these boundaries share child resets.
Tests check skipped branches, custom formats and restored counters. This
does not cover every AMS alignment, tag, or automatic float counter.

Known package layout profiles now originate at an executed package request.
An alias or a macro can issue the request. An inactive branch cannot.
Repeated loads of the same module keep a single profile event. The replay
tests retain the NeurIPS class projection through a versioned snapshot.
ACL 2023 uses two columns with a 6 mm gutter. The A&A and REVTeX reprint
layouts select their own defaults when a package profile does not override
them.

Epoch 12 retires checkpoints from before document class and column commands
emitted their own events. Executed aliases and forwarded class options reach
the layout projection. Before page content starts, column commands select
the initial layout. A later command clears pending floats and starts a fresh
sheet in the requested configuration. The page sequence shares numbering,
content occurrence counts and pending destinations across these boundaries.
Optional full-width opening material and class-specific output routines
still need separate handling.
The scanner still handles graphics dependencies and parts of the event stream.
The built-in anysize shim accepts four expanded absolute margins and rejects
invalid combinations as a unit. Fixed widths now survive asymmetric margins.
Specific class defaults cover elsart, the elsarticle journal models and bioinfo.
They do not implement the full class files.

Serialized input continuations now require readable active sources and a
successful rebase. Invalid UTF-8 cursors are rejected during fragment replay
and page checkpoint capture. A caller can rebuild from an earlier prefix.
These checks do not establish transactional equivalence for all output sinks.

Page capture and replay use the same materialized source bytes after aux
substitutions. Optional shipout replay only replaces the converged build on
equal output, ordered render events and diagnostics. The comparison excludes
the local sequence number that the renderer reassigns in stream order.
It retains the payload, source and all other metadata. Failed or divergent attempts
keep the converged result and record a fallback. This validation requires a
completed aux pass and does not demonstrate skipped execution of the tail.

Epoch 13 invalidates preambles created before the built-in xpatch fallback.
The fallback consumes the target, proposed edits and success code without
executing them. Only the failure branch runs. This protects title layout
from setup text in document hooks. Applying robust command patches remains
outside the fallback's scope.

Epoch 14 invalidates preambles missing the new article defaults and
algorithmic labels. Article theorem declarations retain independent or
shared counter bindings and reset rules across restore. These shims cover
counter expansion and label overrides. Full theorem styling and float
placement remain separate work.

Epoch 15 invalidates preambles with recursive size declarations or unrelated
package commands. The browser's article shim consumes the same operands as
native `\@setsize` and `\@setfontsize`. It does not implement font selection.
The article defaults now include the footnote counter and line spacing macro.
The fancyhdr and todonotes shims register their own commands on package load.
Both algorithmic and algpseudocode accept changes to their loop labels.

Epoch 16 invalidates old class and package definitions. An executed
Elsevier frontmatter environment records its pending title in the VM.
The abstract, keywords, environment end or an explicit title command can
flush it once. Restoration retains pending and consumed states. The ACM
preview consumes publication metadata and supports author and copyright
overrides. These changes do not implement publisher-specific formatting.
Article caption and font-family defaults can be renewed by styles.
Highlighting and proof symbols are scoped to their respective packages.

Epoch 17 rebuilds older preambles after changes to class counters, package
declarations and grouped section arguments. The preview recognizes legacy
document styles and a subset of IOP and algorithm2e commands. A local style
can declare its own subfigure references and publication metadata. Escaped
braces survive bibliography math and multi-byte control symbols no longer
split a UTF-8 scalar. On mixed-encoding inputs the editor and WASI preserve
valid UTF-8 and recover malformed bytes as Windows-1252. The diagnostics
identify each recovered file. Other legacy encodings can require conversion.

The pinned browser harness checks a new saved revision, nonempty SVG pages
and a fresh PDF in an offline Chromium context. The push gate runs the smoke
tier and requires automatic entry selection. A single matching bibliography
breaks ties between equally ranked complete documents. Full comparisons
report lost automatic entry selections separately
from compile failures. The harness verifies availability and freshness.
Visual fidelity, content coverage and edit latency have independent gates.

Above 16 pages, the browser keeps the SVG viewports and destination anchors
for the full document. It prepares glyphs and interactive content near the
scroll position and on the focused page. Leaving the buffered viewport
releases that page's outlines. The underlying page data and complete PDF
remain resident. The browser harness checks every viewport and visits the
first, middle and last page of a long document. A page crash is a failed
import even when the rest of Chromium remains available.

The offline harness checks a separate frontend digest across restarts. At
least one sampled page must contain a drawable primitive. Internal links
scroll the preview to the scaled destination in one operation. Source keys
use the original byte offsets. The editor converts them to UTF-16 indices
with the textarea's normalized line endings.

Use the external suite's optional `--visible-edits 2` on the smoke tier to
measure changes to a source-linked word in each project. The worker requires
a new revision, one paint sample per keyboard input and the replacement word
in the clipped viewport. Missing targets and excluded edits fail the trial.
This workload measures sequential edits in the browser only. It leaves the
paired daemon and browser latency gate and holdout quality targets open.

The published viewer preloads a content-addressed gzip asset on supported
browsers. A worker restart can share the compiled WebAssembly module. The
raw file remains available for clients without gzip decompression support.
First paint, error recovery and steady editing require separate measurements.
Directory imports use document declarations and body markers to suggest
an entry file. The user can change it independently of the current editor
file when a project contains multiple TeX files.
The corpus suite also reports ordered page matches based on distinctive
adjacent word pairs. This helps locate page shifts without changing the
indexed comparison or its thresholds.

The [renderer tests](./renderer-session-plan.md) measure reuse on a changed
page with actual Ghostscript calls. Unsupported paint keeps the page-level
key. Browser page reuse additionally requires identical serialized data,
including source locations. Each WASI build still starts a fresh VM.

The aux convergence loop now derives label pages from actual production display
pages and executed named destinations. VM materialization preserves
`\newpage`, `\clearpage` and `\cleardoublepage` in documents that require aux
processing. Checkpoint epoch 7 invalidates cached input positions and event
prefixes from before this change. The loop still pays legacy metadata layout
costs, which are measured separately. Removing discarded legacy PDF encoding
is an export reduction, not skipped TeX execution. The scanner/VM dual path and
approximate internal semantic coverage remain explicit limitations.

A fixed-seed 1,000-edit sequence now passes strict incremental/clean comparison
for the small 1–3-page internal fixture: 938 successful pairs and 63 intentional
failure pairs, including the initial build, have no semantic/paint/aux/interaction
mismatches. This does not prove arbitrary tail reuse or paper fidelity. Eager
compiler p95 was 1,562.334 ms incremental versus 1,518.585 ms clean on the shared
runner; no total latency improvement or browser latency target is demonstrated.
Detailed workload/counter evidence is in the testing strategy.

A separate 1,000-edit run now covers the production live policy against eager
clean builds, including actual published-manifest commits, failure preservation,
and recovery after every GC. Its shared production outputs also have zero
mismatches across 938 successful and 63 intentional failure pairs. Live compiler
p95 was 65.188 ms on the small 1–3-page fixture. This measures the policy that
removes durable checkpoint overhead and still executes semantics cold; it does
not close persistent execution reuse or the representative-paper latency gate.

The mutation oracle has already caught distinct replay/lexing defects:
changed-source scanner lookahead, a dropped preamble output prefix, and copied
tail checkpoints with outdated source locations after a comment-only edit.
Reuse eligibility now checks the inputs of the saved computation independently
of page output equality. TeX comments discard their endline in the mouth;
comment-only paint invariance is checked separately from source-map updates.
The VM semantic epoch is bumped so persisted checkpoints from the earlier
behavior are invalidated without changing the frozen snapshot wire formats.

### I1 Worker Isolation

Implemented and exercised in Chromium: WASI runs in a dedicated Worker;
request IDs, immutable project inputs, cancellation, timeouts, worker termination
and replacement isolate the UI and preserve the last good preview. The worker
caches the compiled module, while every build still creates its own WASI instance
and filesystem. This completes isolation, not the persistent semantic session
in I2.

### I2 Persistent Compiler Session

Implemented as `tex_engine::session::Session` for the opt-in
[TeX-compatible engine](./adr-execution-core.md), natively and in the browser. The
rest of this section describes the default path, which has no such session.

Replace repeated WASI `_start` execution with a library-style session ABI that
instantiates once and owns:

```rust
pub struct CompilerSession {
    pub project: ProjectSnapshot,
    pub vm: TeXVm,
    pub checkpoints: CheckpointStore,
    pub dependencies: DependencyGraph,
    pub pages: PageStore,
    pub fonts: FontCache,
    pub aux: AuxState,
}
```

Start with safe checkpoints at preamble completion, successful shipout,
top-level input boundaries, and explicitly verified empty page-builder
boundaries.

Prerequisite: `FormatSnapshot`, `ContinuationCheckpoint`, and transactional
semantic/trace/diagnostic sinks pass full-build versus restore/replay
equivalence.

### I3 Replay And Stable-Tail Reuse

Implemented for the opt-in engine: it continues from a snapshot at a page boundary and
compares the whole state, field by field, with the earlier run at each later page. The
exit criteria below are open for the default path.

Reuse the old tail only when all of these match:

- VM execution-state hash;
- next shipped page/display-list hash;
- dependency read set;
- semantic aux state;
- renderer and font-metric version keys.

Page hash equality alone is insufficient because counters, marks, floats,
labels, and output-routine state can affect later pages.

Exit criteria:

- a body edit reuses an unaffected prefix;
- replay stops at a state-stable and page-stable boundary;
- a preamble or mathcode change conservatively invalidates dependent pages;
- build metadata reports replay tokens, checkpoint kind, changed/reused pages,
  math fallbacks, and font fallbacks.

## Following Document-Fidelity Milestone

Completing math does not by itself make the internal renderer a complete LaTeX
typesetter. The next milestone reuses the same box, font, and page artifacts
instead of creating parallel approximations.

Required follow-on work:

- general `HBox`, `VBox`, rule, glue, kern, penalty, insertion, mark, and
  whatsit nodes;
- a shared alignment engine for math arrays and text tables;
- `tabular`, `\halign`, spans, rules, width distribution, and long-table page
  splitting;
- graphics sizing, clipping, trim/viewport, rotation, and browser-safe asset
  decoding/conversion;
- colors, links, destinations, and annotations through `PageDisplayList`;
- footnote insertion, floats, columns, page penalties, and output-routine
  compatibility;
- package capability reports backed by behavior fixtures rather than load-only
  or no-op shim tests.

The WASI profile must diagnose formats that require unavailable external tools.
Native-only conversion success must not be reported as browser parity.

## Test Strategy

### Math Atlas

Create an owned source atlas with one small formula per behavior:

- atom classes and unary/binary demotion;
- all eight styles;
- nested scripts and primes;
- fractions, radicals, operators, and limits;
- fixed and extensible delimiters;
- accents and over/under constructions;
- matrices, cases, alignments, and tags;
- classic and Unicode math alphabets;
- macro expansion, active characters, mathcodes, and local failures.

For every atlas case, retain:

- source and expected diagnostics;
- `MathList` semantic golden;
- `MathBoxTree` geometry golden;
- display-list operation golden;
- native/WASI parity result;
- pinned reference-engine PDF and formula crop.

### Differential Rendering

Render formula crops at 144-300 DPI against pinned pdfTeX/Tectonic and later
XeTeX/LuaTeX profiles. Apply a bounded translation registration before
measuring IoU. Also measure baseline, math axis, bounding box, distance-field
error, glyph coverage, and extracted-text order.

Whole-page IoU remains useful for pagination regressions but is not the primary
math metric.

### CI Layers

Default CI:

- model serialization and math-list goldens;
- box geometry and display-list goldens;
- compact font bundle and native/WASI parity;
- browser PDF/page-artifact tests;
- small registered raster atlas.

Push CI:

- broader component atlas;
- selected classic package and alignment fixtures;
- external-reference differential report artifact.

Nightly/manual CI:

- ignored long tests and a multi-revision performance and cache sweep on a
  synthetic document (`nightly.yml`, the sweep applies no limit);
- full licensed paper corpus (the weekly run in `latexd-tests`).

No workflow yet:

- generated grammar/metamorphic formulas;
- Unicode/OpenType profile.

## Observability Contract

`build-meta.json` must identify the layer that degraded:

```json
{
  "compile_mode": "incremental",
  "checkpoint": { "restored": true, "kind": "shipout" },
  "replay": { "tokens": 4192, "files": 2 },
  "pages": { "total": 12, "changed": 1, "reused": 11 },
  "math": {
    "expressions": 39,
    "structured": 36,
    "fallback": 3,
    "unsupported_commands": 2,
    "missing_glyphs": 1
  },
  "fonts": { "resolved": 8, "fallbacks": 0 }
}
```

Required diagnostic codes begin with:

- `MATH_UNSUPPORTED_COMMAND`;
- `MATH_MISSING_GLYPH`;
- `MATH_LAYOUT_LIMIT`;
- `FONT_RESOLUTION_FALLBACK`;
- `PACKAGE_SHIM_NOOP`;
- `INCREMENTAL_CHECKPOINT_MISS`;
- `BROWSER_PAGE_ARTIFACT_MISMATCH`.

## Resource Limits And Recovery

The VM and layout engine enforce explicit budgets for expansion steps, math-list
nodes, nesting depth, alignment rows/cells, delimiter assembly pieces, and
diagnostic payload size.

Recovery occurs at balanced group, field, row, or formula boundaries. It must
not silently delete visible input or convert the entire expression to one text
run.

## Commit-Sized Delivery Order

1. Browser PDF bootstrap and compiler-owned page artifacts can proceed directly
   in the browser/WASI lane.
2. Extend the completed hermetic `FontResolver`/classic-manifest slice with
   full TFM math metrics, encoding/VF support, and browser outline artifacts.
3. Complete the direct VM foundation batches through execution-owned
   `SemanticSink`.
4. Add `tex-math-model` serialization and source-reference goldens.
5. Add the VM math builder for atoms, groups, styles, and scripts.
6. Add fractions, operators, radicals, accents, delimiters, and local recovery.
7. Complete TFM metrics and fixed-point math list-to-box differential gates.
8. Add the shared alignment engine for matrices, cases, AMS rows, and tags.
9. Complete continuation snapshots before persistent `CompilerSession`.
10. Add stable-tail replay and build metadata.
11. Add OpenType MATH and the Unicode profile.
12. Retire raw-source layout parsing and Unicode symbol special cases.

Each commit must leave legacy behavior available only where the next boundary
has not migrated. A migrated capability requires a model golden, layout golden,
and visible-output test before its legacy branch is removed.

## Explicit Non-Solutions

The following do not count as progress toward native TeX math:

- adding more command-to-Unicode substitutions as the canonical path;
- using `normalized_text` to position formulas;
- separate inline and display parsers;
- flattening matrices or alignments into prose;
- treating package no-op shims as support;
- resolving WASI fonts through runtime `kpsewhich`;
- letting PDF, SVG, Canvas, or Skia choose math metrics or layout;
- starting authoritative MathList generation before VM execution owns semantic
  events;
- calling repeated fresh-VM builds incremental;
- using only whole-page IoU to claim formula fidelity.

## Reference Implementations

- Tectonic/XeTeX math code is an executable geometry oracle and a reference for
  TeX math-list behavior:
  <https://github.com/tectonic-typesetting/tectonic/blob/master/crates/engine_xetex/xetex/xetex-math.c>
- The OpenType MATH table defines the Unicode-math metric substrate:
  <https://learn.microsoft.com/en-us/typography/opentype/otspec190/math>
- Typst provides a useful Rust/OpenType MATH implementation reference:
  <https://github.com/typst/typst/tree/main/crates/typst-layout/src/math>
- KaTeX is useful for atom, spacing, delimiter, and test organization, but is
  not the compatibility definition:
  <https://github.com/KaTeX/KaTeX/tree/main/src>
- MathJax and MathML are references for the accessibility sidecar, not the
  canonical TeX layout model:
  <https://docs.mathjax.org/en/v4.0/advanced/model.html>
- PDF.js is the browser bootstrap renderer:
  <https://github.com/mozilla/pdf.js>

Reference source is not copied without a per-file license audit. Behavioral
oracle use and clean-room reimplementation are the defaults.
