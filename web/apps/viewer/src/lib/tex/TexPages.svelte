<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import type { PDFDocumentLoadingTask, PDFDocumentProxy } from "pdfjs-dist";
  import { drawPdfPage, loadPdfEngine, pdfPageLayers, type PdfEngine } from "../pdf-page";
  import type { PagePlace } from "./synctex.ts";

  let { pdf, zoom, onSource, onShown }: {
    pdf: Uint8Array;
    /** One fits a page into the width. */
    zoom: number;
    onSource: (page: number, x: number, y: number) => void;
    /** Called when the pages that can be seen are those of `pdf`. */
    onShown: (pdf: Uint8Array) => void;
  } = $props();

  type Opened = { pdf: Uint8Array; task: PDFDocumentLoadingTask; document: PDFDocumentProxy; drawing: number };

  let viewport: HTMLDivElement;
  let sizes = $state.raw<{ width: number; height: number }[]>([]);
  let marker = $state.raw<(PagePlace & { key: number }) | null>(null);
  const holders: HTMLElement[] = [];
  const nearby = new Set<number>();
  const drawn = new Map<number, { source: Opened; width: number }>();
  let engine: Promise<PdfEngine> | null = null;
  let current: Opened | null = null;
  let observer: IntersectionObserver | null = null;
  let pumping = false;
  let closed = false;

  async function open(data: Uint8Array) {
    engine ??= loadPdfEngine();
    // pdf.js gives the data away to its worker.
    const task = (await engine).open(data.slice());
    const document = await task.promise;
    const found = [];
    for (let number = 1; number <= document.numPages; number += 1) {
      const { width, height } = (await document.getPage(number)).getViewport({ scale: 1 });
      found.push({ width, height });
    }
    if (closed || pdf !== data) {
      void task.destroy();
      return;
    }
    const previous = current;
    current = { pdf: data, task, document, drawing: 0 };
    sizes = found;
    await tick();
    for (const index of [...drawn.keys()].filter((index) => index >= found.length)) {
      drawn.delete(index);
      nearby.delete(index);
    }
    await pump();
    if (previous && !previous.drawing) {
      void previous.task.destroy();
    }
  }

  /** Draws the pages near the visible ones that are out of date. The old page stays until then. */
  async function pump() {
    if (pumping) {
      return;
    }
    pumping = true;
    try {
      while (!closed && current) {
        const source = current;
        const next = [...nearby].filter((index) => index < sizes.length).filter((index) => {
          const done = drawn.get(index);
          return done?.source !== source || Math.abs(done.width - holders[index].clientWidth) > 1;
        }).sort((left, right) => distance(left) - distance(right))[0];
        if (next === undefined) {
          onShown(source.pdf);
          break;
        }
        await draw(source, next);
      }
    } catch (error) {
      console.warn("latexd: cannot draw a page", error);
    } finally {
      pumping = false;
    }
  }

  function distance(index: number) {
    const page = holders[index].getBoundingClientRect();
    const seen = viewport.getBoundingClientRect();
    return Math.max(0, page.top - seen.bottom, seen.top - page.bottom);
  }

  async function draw(source: Opened, index: number) {
    const holder = holders[index];
    const width = holder.clientWidth;
    const scale = width / sizes[index].width;
    source.drawing += 1;
    try {
      const page = await source.document.getPage(index + 1);
      const { canvas, viewport: size } = await drawPdfPage(page, scale, Math.max(1, window.devicePixelRatio || 1));
      if (closed || !nearby.has(index)) {
        return;
      }
      holder.style.setProperty("--total-scale-factor", String(scale));
      holder.style.setProperty("--scale-round-x", "1px");
      holder.style.setProperty("--scale-round-y", "1px");
      holder.replaceChildren(canvas);
      drawn.set(index, { source, width });
      void pdfPageLayers(await engine!, page, size, (annotation) => link(source, annotation)).then((layers) => {
        if (canvas.parentNode === holder) {
          holder.append(...layers);
        }
      }, () => {});
    } finally {
      source.drawing -= 1;
      if (source !== current && !source.drawing) {
        void source.task.destroy();
      }
    }
  }

  function link(source: Opened, annotation: { url?: string; dest?: unknown }) {
    const element = document.createElement("a");
    if (annotation.url) {
      element.href = annotation.url;
      element.target = "_blank";
      element.rel = "noopener noreferrer";
      return element;
    }
    if (!annotation.dest) {
      return null;
    }
    element.href = "#";
    element.addEventListener("click", (event) => {
      event.preventDefault();
      void follow(source, annotation.dest);
    });
    return element;
  }

  async function follow({ document }: Opened, destination: unknown) {
    const target = typeof destination === "string" ? await document.getDestination(destination) : destination;
    if (!Array.isArray(target)) {
      return;
    }
    const index = typeof target[0] === "number" ? target[0] : await document.getPageIndex(target[0]);
    const top = target[1]?.name === "XYZ" && typeof target[3] === "number" ? sizes[index].height - target[3] : 0;
    reveal({ page: index + 1, x: 0, y: top, height: 14 }, true);
  }

  /** Marks a place and scrolls to it, if it cannot be seen or `always`. */
  export function reveal(place: PagePlace, always = false) {
    const holder = holders[place.page - 1];
    if (!holder || place.page > sizes.length) {
      return;
    }
    const scale = holder.clientWidth / sizes[place.page - 1].width;
    const top = holder.getBoundingClientRect().top - viewport.getBoundingClientRect().top + place.y * scale;
    if (always || top < 0 || top + place.height * scale > viewport.clientHeight) {
      viewport.scrollBy({ top: top - viewport.clientHeight / 3, behavior: "smooth" });
    }
    marker = { ...place, key: (marker?.key ?? 0) + 1 };
  }

  function click(event: MouseEvent, index: number) {
    if ((event.target as Element).closest("a") || !window.getSelection()?.isCollapsed) {
      return;
    }
    const page = holders[index].getBoundingClientRect();
    const scale = page.width / sizes[index].width;
    onSource(index + 1, (event.clientX - page.left) / scale, (event.clientY - page.top) / scale);
  }

  function hold(index: number) {
    return (node: HTMLElement) => {
      holders[index] = node;
      node.dataset.index = String(index);
      observer?.observe(node);
      return () => {
        observer?.unobserve(node);
        nearby.delete(index);
        drawn.delete(index);
      };
    };
  }

  onMount(() => {
    observer = new IntersectionObserver((entries) => {
      for (const { target, isIntersecting } of entries) {
        const index = Number((target as HTMLElement).dataset.index);
        if (isIntersecting) {
          nearby.add(index);
        } else if (nearby.delete(index)) {
          drawn.delete(index);
          target.replaceChildren();
        }
      }
      void pump();
    }, { root: viewport, rootMargin: "900px 0px" });
    for (const holder of holders) {
      observer.observe(holder);
    }
    let settled: ReturnType<typeof setTimeout>;
    const resized = new ResizeObserver(() => {
      clearTimeout(settled);
      settled = setTimeout(() => void pump(), 150);
    });
    resized.observe(viewport);
    return () => {
      closed = true;
      clearTimeout(settled);
      observer?.disconnect();
      resized.disconnect();
      void current?.task.destroy();
      void engine?.then((loaded) => loaded.destroy(), () => {});
    };
  });

  $effect(() => {
    const data = pdf;
    untrack(() => void open(data).catch((error) => console.warn("latexd: cannot open the PDF", error)));
  });

  $effect(() => {
    void zoom;
    void tick().then(pump);
  });
</script>

<div class="pages" bind:this={viewport} data-pages={sizes.length} aria-label="Typeset pages" role="region">
  {#each sizes as size, index (index)}
    <!-- Finding the source by a click is an addition for those who use a pointer. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div
      class="page"
      style:width={`${zoom * 100}%`}
      style:max-width={`${zoom * 60}rem`}
      style:aspect-ratio={`${size.width} / ${size.height}`}
      onclick={(event) => click(event, index)}
    >
      <div class="page__content" {@attach hold(index)}></div>
      {#if marker?.page === index + 1}
        {#key marker.key}
          <div
            class="page__marker"
            style:top={`${(marker.y / size.height) * 100}%`}
            style:height={`${(Math.max(8, marker.height) / size.height) * 100}%`}
          ></div>
        {/key}
      {/if}
    </div>
  {/each}
</div>

<style>
  .pages {
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    align-items: safe center;
    gap: 1rem;
    height: 100%;
    overflow: auto;
    padding: 1rem;
    background: #dfe3ea;
  }

  .page {
    position: relative;
    flex: none;
    background: #fff;
    box-shadow: 0 1px 3px rgba(25, 32, 52, 0.25);
  }

  .page__content,
  .page__content :global(canvas) {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    line-height: 1;
  }

  .page__marker {
    position: absolute;
    left: 2%;
    right: 2%;
    border-radius: 3px;
    background: rgba(13, 148, 136, 0.28);
    pointer-events: none;
    animation: fade 1.6s ease-out forwards;
  }

  @keyframes fade {
    to {
      opacity: 0;
    }
  }

  .page__content :global(.page-pdf__text) {
    position: absolute;
    inset: 0;
    overflow: clip;
    text-align: initial;
    transform-origin: 0 0;
  }

  .page__content :global(.page-pdf__text :is(span, br)) {
    position: absolute;
    color: transparent;
    white-space: pre;
    cursor: text;
    transform-origin: 0 0;
  }

  .page__content :global(.page-pdf__text > :not(.markedContent)),
  .page__content :global(.page-pdf__text .markedContent span:not(.markedContent)) {
    z-index: 1;
  }

  .page__content :global(.page-pdf__text ::selection) {
    background: rgba(13, 148, 136, 0.3);
  }

  .page__content :global(.page-pdf__link) {
    position: absolute;
    z-index: 2;
  }

  .page__content :global(.page-pdf__link:hover) {
    background: rgba(13, 148, 136, 0.14);
  }

  @media (max-width: 800px) {
    .pages {
      padding: 0.5rem;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .page__marker {
      animation-timing-function: steps(1);
    }
  }
</style>
