# Renderer Session Plan

## Purpose

`latexd` uses a shared renderer actor to reuse decoded pages and tiles during
editing. For pages too large to cache, Ghostscript renders clipped regions.
The next backend experiment is to keep Ghostscript page and device setup alive
across uncached requests.

This document narrows that work so it does not sprawl into unrelated M7/M8/M9 areas.

## Current State

- `CliRenderer` shells out per cold render.
- `GsApiRenderer` reuses `libgs` loading and runtime objects, but still pays `init_with_args` and device setup on a cold render.
- `latexd` caches rendered PNGs in memory and on disk, and deduplicates concurrent misses.
- Viewer-driven `viewport_changed` prewarms likely pages, but only after build output exists.
- Each document root and renderer mode has one actor. It keeps recent revision
  metadata under revision and page limits. Page and source-jump lookups consult
  the actor before falling back to disk.
- The actor keeps up to eight decoded pages within 64 MiB. The key combines the
  paint hash, raster dimensions and canonical zoom. Tile misses on these pages
  reuse one raster, including across revisions.
- For an oversized page, the actor asks either Ghostscript backend for one
  clipped rectangle, or two for a sparse batch of misses. Each device uses two
  pixels of padding clipped to the page edges. Backends without region support
  still rasterize the page once and crop the requested tiles.
- A separate 64 MiB RGBA cache keeps up to 192 tiles, at most 32 per page and
  revision. A hit requires matching paint, raster dimensions, zoom bucket and
  exact rectangle. For supported internal PDFs, matching paint is evaluated
  per tile. Other pages use the whole-page hash. Moving a page or reusing an
  unchanged tile after an edit transfers ownership to the new revision and
  refreshes the public page ID, content hash and digest. Detaching the previous
  revision releases only the tiles it still owns.
- Prewarm prioritizes the current page, then visible and adjacent pages. It
  shares the first-tile cache and suppresses duplicate work per revision, page
  and zoom. An oversized page can warm its first tile without a full raster.
  Prewarm writes no PNG cache entries.
- The renderer debug snapshot reports `tile_cache_bytes`, `tile_cache_byte_budget`
  and recent render/reuse counts. The `full_page_raster` counters include actual
  backend calls and successful pixels, with separate region counts and pixels
  avoided relative to one full page per successful clipped batch. A split counts
  as one cache miss and two backend calls. If the second call fails, the first
  call's pixels and slices remain counted, the caller receives an error and the
  batch earns no savings. These counters restart with the actor. The daemon also
  exposes latency summaries, recent events and attachment, eviction, restart
  and fallback counts.

## Constraints

- Actor Ghostscript `gsapi_*` calls, runtime creation, instance resets and destruction use one dedicated OS thread. The actor does not adopt a runtime initialized on another thread.
- Transparent PDFs cannot rely on `display_update`; rectangle request must be the steady-state path.
- The renderer is a preview accelerator. It must not become the owner of document invalidation or checkpoint policy.

## Phase 1: Document Render Session

Target: one long-lived render actor per active revision family.

- Add `RenderSessionKey = (doc_root, compiler_profile, renderer_mode)`.
- Keep one actor/task per key, with a single-thread execution lane for all `gsapi_*` calls.
- Move current runtime-pool selection behind the actor so callers only ask for `render_page` / `render_tiles`.
- Teach the actor to load a page PDF once, keep the page/device context alive for a short idle window, and serve repeated zoom/tile requests without reinitializing Ghostscript immediately.

Done when:

- repeated cold page requests for the same revision hit the same actor/session
- `latexd` no longer constructs a fresh `GsApiRenderer` path for every miss

## Phase 2: Revision Attachment and Reuse

Target: separate renderer-session lifetime from revision artifact lifetime.

- Introduce explicit `attach_revision(rev, page_metadata)` and `detach_revision(rev)` messages.
- Let a session hold multiple nearby revisions so unchanged pages reused from `rev-N` can still be rasterized while `rev-(N+1)` is active.
- Track per-page source PDF path and content hash inside the actor, not only in HTTP handlers.
- Keep a small LRU of attached revisions; evict by idle time and memory budget.

Done when:

- mixed old/new page stacks no longer force ad hoc path lookups in request handlers
- reused page artifacts remain renderable after several incremental builds without rebuilding session state

## Phase 3: Rectangle-Request Tile Path

### Local paint after an edit

The daemon records a bounded in-memory index when the internal compiler emits
a page for Ghostscript. The index is scoped to a compiler driver and checks the
immutable PDF path, page content hash and dimensions. It keeps at most 48 pages
of 2,048 operations each, with up to 6 MiB of operation data. It retains no
PDF bytes or source text. An evicted page and a page recovered from disk start
without this index. Their tiles can still match by whole-page hash.

Each tile hashes marks in display-list order at the canonical scale, with a
four-pixel margin for edge rasterization. Filled rules use their rectangles.
Bundled Computer Modern text uses full-width bands extending four em above
and below the baseline to cover Type 1 glyph overhang and math extensions.
Text that can use a system font contributes to every tile. The digest includes
typeface, size, placement, text, resolved font and glyph data. A source-only
offset change does not move ink. A clip or graphics-state change affects every
tile. The current index excludes fractional page dimensions, image operations
(including rotated and imported forms), external PDFs and mock rendering.

Tile hits avoid raster work when all requested rectangles match. If a
small page has even one miss the backend can still rasterize the whole page.
Full-page and PNG cache keys keep the whole-page identity. The actor uses the
same local paint checks on prewarm and foreground requests.

Run `cargo test -p latexd --lib renderer_paint` for the cache and compiler
checks. With `gs` on PATH the partial-edit test compares a mixed batch against
an independent fresh raster after editing the first line. It requires three
cold slices for the two original tiles plus one changed tile, and verifies
that the reused tile contains actual ink. At 8× zoom a separate two-tile
test edits one of two distant rules. It checks that the 4,896 × 6,336 page
requires only three 260 × 260 clipped devices across both revisions.

### Planning cold rectangles

The actor compares horizontal and vertical cuts through the midpoint of the
padded bounding rectangle. Each tile stays whole, assigned by the center of
its visible portion. The actor picks the cheaper cut only when it saves at
least 1,048,576 pixels and at least half the original area after padding.
These thresholds limit extra device setup. The planner takes a fixed number
of linear passes and preserves request order, including duplicates.

This optimization applies within a batch. It does not combine independent
HTTP requests. Dense batches and single-tile requests keep one device. A
widely scattered batch may still cover most of a page. Ghostscript opens a
fresh device per region, so fewer pixels alone do not establish a latency
improvement. The next step is to evaluate a persistent rectangle-request session
for repeated misses.

- Add a dedicated `GsApiTileRenderer` path that enters rectangle-request mode once per page/session.
- Keep a per-page display-list handle inside the actor.
- Convert viewport tile requests into rectangle batches and satisfy them directly from Ghostscript.
- Preserve the actor's tile reuse and request ordering for mixed batches.
- Keep `CliRenderer` as fallback and test oracle, but do not extend it further.

Done when:

- tile endpoints can render only requested rectangles
- repeated identical tile requests stay inside the actor-owned rect cache
- mixed cached+uncached tile batches only render missing rectangles
- full-page rasterization becomes fallback, not the primary tile path

Run `cargo test -p latexd --lib renderer` for the actor and cache regressions.
With `gs` on PATH, the oversized-page test requests a red tile, moves the page,
then requests that tile and its blue neighbor. The two cold rectangles must
account for exactly 135,200 rasterized pixels including padding, with no full
page retained. A second test adds a green tile at the opposite page edge and
requests four tiles in one batch, including the red tile twice. It checks the
colors in request order and expects 200,724 rasterized pixels across two
regions (516 × 260 and 258 × 258) on a 4096 × 4608 page.
Run `cargo test -p tex-render-gs` for fractional page sizes,
rotation, scaling, seam coverage and device reset checks. The CLI and library
checks skip when their respective Ghostscript dependency is unavailable.

## Phase 4: Session-Aware Prewarm

Target: align browser viewport hints with actor/session state.

- Change prewarm from “render this PNG now” to “ensure this page/session is attached and its display list is warm”.
- Prioritize current page, then visible pages, then adjacent pages.
- Carry zoom buckets into prewarm scheduling only after page/session warmup succeeds.

Done when:

- first visible tile after scroll usually reuses an attached page session
- prewarm does not create duplicate session work across concurrent viewers

## Phase 5: Failure and Metrics

Target: make the session path operable.

- Add counters for actor spawn, attach, detach, page warm, rectangle render, fallback full render, and crash/restart.
- Keep a small recent event ring keyed by revision/page id so restart/fallback churn is inspectable without tailing logs.
- If a session crashes, discard only renderer state and fall back to cached PNG or `gs-cli`; do not poison document state.
- Emit structured logs keyed by revision and page id.

Done when:

- renderer-session failures degrade to existing cache/fallback paths
- latency improvements and regressions are measurable

## Recommended Order

1. Phase 1 actor/session wrapper
2. Phase 2 revision attachment
3. Phase 5 metrics/failure hooks
4. Compare the clipped device and bounded caches with a persistent rectangle-request backend
5. Phase 4 session-aware prewarm tuning

This order keeps the first step small: stabilize ownership and lifecycle before chasing rectangle-request performance.
