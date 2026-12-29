<script lang="ts">
  import type { createBrowserPageObserver } from "./display-list-renderer";
  import { engineRunAt } from "./engine-source";
  import type { EnginePageView } from "./engine-preview.svelte";
  import type { EngineDrawing, EngineSourceMap } from "./tex-engine-protocol";

  type SourceRun = NonNullable<ReturnType<typeof engineRunAt>>;

  let {
    page,
    pageNumber,
    revision,
    zoom = 1,
    release = false,
    observePage,
    draw,
    sourceMap,
    onSourceHover,
    onSourceSelect
  }: {
    page: EnginePageView;
    pageNumber: number;
    /** Changes with every build. The source map of a page belongs to one build. */
    revision: number;
    zoom?: number;
    /** Give up the bitmap while the page is far away. */
    release?: boolean;
    observePage: ReturnType<typeof createBrowserPageObserver>;
    draw: (page: string, width: number) => Promise<EngineDrawing>;
    sourceMap: (page: string) => Promise<EngineSourceMap>;
    onSourceHover?: (run: SourceRun | null) => void;
    onSourceSelect?: (run: SourceRun) => void;
  } = $props();

  // A new size comes in many steps while a window is resized.
  const RESIZE_DELAY_MS = 120;

  let canvas: HTMLCanvasElement;
  let nearby = $state(false);
  let cssWidth = $state(0);
  let shown = $state.raw<{ page: string; pixels: number; text: string } | null>(null);
  let problem = $state("");
  let hovered = $state.raw<SourceRun | null>(null);
  let map: { page: string; revision: number; value: Promise<EngineSourceMap> } | null = null;

  const pixels = $derived(Math.round(cssWidth * (globalThis.devicePixelRatio || 1)));
  const current = $derived(shown?.page === page.page_id);

  function trackViewport(node: HTMLElement) {
    return observePage(node, (visible) => { nearby = visible; });
  }

  // The old picture stays until the new one is ready.
  $effect(() => {
    void revision; // A failed drawing is tried again after the next build.
    const wanted = { page: page.page_id, pixels };
    if (!nearby) {
      if (release && shown) {
        canvas.width = canvas.height = 0;
        shown = null;
      }
      return;
    }
    if (!pixels || (shown?.page === wanted.page && shown.pixels === pixels)) return;
    let live = true;
    const timer = setTimeout(async () => {
      try {
        const { bitmap, text } = await draw(wanted.page, pixels);
        if (!live) {
          bitmap.close();
          return;
        }
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        canvas.getContext("bitmaprenderer")?.transferFromImageBitmap(bitmap);
        shown = { ...wanted, text };
        problem = "";
      } catch (error) {
        // An abandoned drawing is followed by another build or its message.
        if (live && (error as Error)?.name !== "AbortError") {
          problem = error instanceof Error ? error.message : String(error);
        }
      }
    }, shown?.page === wanted.page ? RESIZE_DELAY_MS : 0);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });

  $effect(() => {
    void page.page_id;
    void revision;
    hovered = null;
  });

  async function runAt(event: MouseEvent) {
    const box = canvas.getBoundingClientRect();
    if (!current || !box.width) return null;
    const x = (event.clientX - box.left) / box.width * page.width_pt;
    const y = (event.clientY - box.top) / box.height * page.height_pt;
    const wanted = { page: page.page_id, revision };
    if (map?.page !== wanted.page || map.revision !== revision) {
      map = { ...wanted, value: sourceMap(wanted.page) };
    }
    const value = await map.value.catch(() => null);
    // A build has ended in the meantime.
    if (!value || page.page_id !== wanted.page || revision !== wanted.revision) return null;
    return engineRunAt(value, x, y);
  }

  async function hover(event: PointerEvent) {
    const run = await runAt(event);
    if (run?.file === hovered?.file && run?.start === hovered?.start) return;
    hovered = run;
    onSourceHover?.(run);
  }

  function leave() {
    hovered = null;
    onSourceHover?.(null);
  }

  async function select(event: MouseEvent) {
    const run = await runAt(event);
    if (run) onSourceSelect?.(run);
  }
</script>

<article
  {@attach trackViewport}
  bind:clientWidth={cssWidth}
  class="engine-page"
  tabindex="-1"
  aria-label={`Rendered page ${pageNumber}`}
  data-page-id={page.page_id}
  data-page-rendered={current ? "true" : "false"}
  style={`aspect-ratio: ${page.width_pt} / ${page.height_pt}; width: min(${zoom * 100}%, ${page.width_pt * 4 / 3 * zoom}px)`}
>
  <!-- The text of the page follows for readers that can not see the canvas. A click is
       only a shortcut to a place in the editor. -->
  <canvas
    bind:this={canvas}
    aria-hidden="true"
    class:engine-page__linked={hovered !== null}
    onpointermove={(event) => void hover(event)}
    onpointerleave={leave}
    onclick={(event) => void select(event)}
  ></canvas>
  {#if hovered}
    <span
      class="engine-page__source"
      style:left={`${hovered.left / page.width_pt * 100}%`}
      style:top={`${hovered.top / page.height_pt * 100}%`}
      style:width={`${(hovered.right - hovered.left) / page.width_pt * 100}%`}
      style:height={`${(hovered.bottom - hovered.top) / page.height_pt * 100}%`}
    ></span>
  {/if}
  {#if problem && !current}
    <p class="engine-page__problem">This page could not be drawn: {problem}</p>
  {/if}
  <p class="engine-page__text">{current ? shown?.text : ""}</p>
  <span class="engine-page__number">{pageNumber}</span>
</article>

<style>
  .engine-page {
    position: relative;
    box-sizing: border-box;
    margin: 0 auto;
    overflow: hidden;
    color: #17130f;
    background: white;
    box-shadow: 0 18px 48px rgba(20, 16, 12, 0.25);
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
  }

  .engine-page__linked {
    cursor: pointer;
  }

  .engine-page__source {
    position: absolute;
    border-radius: 2px;
    background: rgba(198, 84, 32, 0.2);
    pointer-events: none;
  }

  .engine-page__text {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip-path: inset(50%);
  }

  .engine-page__problem {
    position: absolute;
    inset: 1rem 1rem auto;
    margin: 0;
    padding: 0.6rem 0.9rem;
    border-radius: 0.6rem;
    background: #f6e3d9;
    font: 0.9rem/1.4 "Source Sans 3", sans-serif;
  }

  .engine-page__number {
    position: absolute;
    right: 1rem;
    bottom: 0.7rem;
    padding: 0.2rem 0.45rem;
    border-radius: 999px;
    color: #5c4c3e;
    background: rgba(255, 254, 249, 0.88);
    font: 600 0.72rem/1 "Source Sans 3", sans-serif;
    pointer-events: none;
  }
</style>
