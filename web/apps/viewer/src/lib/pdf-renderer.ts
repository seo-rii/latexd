import type {
  PdfPageHost,
  PdfPageView,
  PdfRenderer,
  PreviewLocation
} from "@latexd/viewer-core";
import type { PDFDocumentLoadingTask, PDFPageProxy } from "pdfjs-dist";

import { linkDestination } from "./link-destination";

type Pdfjs = typeof import("pdfjs-dist");
type OpenPdf = { task: PDFDocumentLoadingTask; page: PDFPageProxy; url: string };

const RETRY_MS = 1500;
/** Somewhat more than a page, so that neighbours are ready before they are seen. */
const NEARBY = "1200px 0px";
const MAX_CANVAS_PIXELS = 32_000_000;

/** The daemon did not answer, which says nothing about the PDF itself. */
class Unavailable extends Error {}

// Character maps, base fonts and image decoders that some included figures need.
const support = import.meta.glob<string>(
  [
    "/node_modules/pdfjs-dist/cmaps/*.bcmap",
    "/node_modules/pdfjs-dist/standard_fonts/*.{pfb,ttf}",
    "/node_modules/pdfjs-dist/wasm/*.wasm"
  ],
  { query: "?url&no-inline", import: "default", eager: true }
);
const supportUrls = new Map(
  Object.entries(support).map(([path, url]) => [path.slice(path.lastIndexOf("/") + 1), url])
);

async function supportFile(name: string): Promise<Uint8Array> {
  const url = supportUrls.get(name);
  const response = url ? await fetch(url) : null;
  if (!response?.ok) {
    throw new Error(`missing PDF support file ${name}`);
  }
  return new Uint8Array(await response.arrayBuffer());
}

class CMapReaderFactory {
  async fetch({ name }: { name: string }) {
    return { cMapData: await supportFile(`${name}.bcmap`), isCompressed: true };
  }
}

class FileFactory {
  fetch({ filename }: { filename: string }) {
    return supportFile(filename);
  }
}

/** Draws PDF pages with pdf.js, which is loaded when the first page needs it. */
export function createPdfRenderer(): PdfRenderer {
  let engine: Promise<{ pdfjs: Pdfjs; open: (data: Uint8Array, url: string) => PDFDocumentLoadingTask }> | null = null;
  let stopWorker = () => {};
  let destroyed = false;
  let complete: { url: string; task: Promise<PDFDocumentLoadingTask> } | null = null;

  const load = () => {
    engine ??= Promise.all([
      import("pdfjs-dist/legacy/build/pdf.mjs") as Promise<Pdfjs>,
      import("pdfjs-dist/legacy/build/pdf.worker.min.mjs?url")
    ]).then(([pdfjs, { default: workerSrc }]) => {
      pdfjs.GlobalWorkerOptions.workerSrc = workerSrc;
      const worker = new pdfjs.PDFWorker();
      stopWorker = () => worker.destroy();
      if (destroyed) {
        stopWorker();
      }
      return {
        pdfjs,
        open: (data, url) => pdfjs.getDocument({
          data,
          worker,
          docBaseUrl: url,
          CMapReaderFactory,
          StandardFontDataFactory: FileFactory,
          WasmFactory: FileFactory,
          useWorkerFetch: false,
          verbosity: pdfjs.VerbosityLevel.ERRORS
        })
      };
    });
    return engine;
  };

  const open = async (relativeUrl: string) => {
    const url = new URL(relativeUrl, document.baseURI).href;
    const { open } = await load();
    const response = await fetch(url).catch(() => null);
    if (!response?.ok) {
      throw new Unavailable(`cannot fetch ${relativeUrl}`);
    }
    return open(new Uint8Array(await response.arrayBuffer()), url);
  };

  const createPage = (host: PdfPageHost): PdfPageView => {
    const { container } = host;
    let wanted: { url: string; zoom: number } | null = null;
    let drawn: { url: string; scale: number } | null = null;
    let current: OpenPdf | null = null;
    let nearby = false;
    let running = false;
    let closed = false;
    let retry: ReturnType<typeof setTimeout> | null = null;

    const scaleFor = (zoom: number) => zoom * Math.max(1, window.devicePixelRatio || 1);
    const upToDate = () => !wanted
      || (drawn?.url === wanted.url && drawn.scale === scaleFor(wanted.zoom));
    const release = () => {
      void current?.task.destroy();
      current = null;
      drawn = null;
      delete container.dataset.drawn;
      container.replaceChildren();
    };

    const draw = async ({ url, zoom }: { url: string; zoom: number }) => {
      const { pdfjs } = await load();
      let source = current;
      if (source?.url !== url) {
        const task = await open(url);
        try {
          source = { task, url, page: await (await task.promise).getPage(1) };
        } catch (error) {
          void task.destroy();
          throw error;
        }
      }
      const page = source.page;
      const viewport = page.getViewport({ scale: zoom });
      const canvas = document.createElement("canvas");
      const pixels = Math.min(
        scaleFor(zoom) / zoom,
        Math.sqrt(MAX_CANVAS_PIXELS / (viewport.width * viewport.height))
      );
      canvas.width = Math.ceil(viewport.width * pixels);
      canvas.height = Math.ceil(viewport.height * pixels);
      try {
        await page.render({
          canvas,
          viewport,
          transform: [canvas.width / viewport.width, 0, 0, canvas.height / viewport.height, 0, 0]
        }).promise;
      } catch (error) {
        if (source !== current) {
          void source.task.destroy();
        }
        throw error;
      }
      if (closed) {
        void source.task.destroy();
        return;
      }
      if (source !== current) {
        void current?.task.destroy();
        current = source;
      }
      container.style.setProperty("--total-scale-factor", String(zoom));
      container.style.setProperty("--scale-round-x", "1px");
      container.style.setProperty("--scale-round-y", "1px");
      container.replaceChildren(canvas);
      drawn = { url, scale: scaleFor(zoom) };
      container.dataset.drawn = url;
      host.onSize({ width: viewport.width / zoom, height: viewport.height / zoom });

      // Text and links are conveniences. The page is complete without them.
      try {
        const text = document.createElement("div");
        text.className = "page-pdf__text";
        await new pdfjs.TextLayer({
          textContentSource: page.streamTextContent(),
          container: text,
          viewport
        }).render();
        const links = [];
        for (const annotation of await page.getAnnotations()) {
          const link = annotation.subtype === "Link" ? linkElement(annotation) : null;
          if (link) {
            const [x1, y1, x2, y2] = viewport.convertToViewportRectangle(annotation.rect);
            link.className = "page-pdf__link";
            link.style.left = `${(Math.min(x1, x2) / viewport.width) * 100}%`;
            link.style.top = `${(Math.min(y1, y2) / viewport.height) * 100}%`;
            link.style.width = `${(Math.abs(x2 - x1) / viewport.width) * 100}%`;
            link.style.height = `${(Math.abs(y2 - y1) / viewport.height) * 100}%`;
            links.push(link);
          }
        }
        if (canvas.parentNode === container) {
          container.append(text, ...links);
        }
      } catch (error) {
        console.warn("latexd: no text or links for a page", error);
      }
    };

    const linkElement = (annotation: { url?: string; dest?: unknown }) => {
      const destination = typeof annotation.dest === "string"
        ? annotation.dest
        : annotation.url
          ? linkDestination(annotation.url, window.location.origin)
          : null;
      if (destination === null && !annotation.url) {
        return null;
      }
      const link = document.createElement("a");
      link.addEventListener("click", (event) => {
        event.stopPropagation();
        if (destination !== null) {
          event.preventDefault();
          host.onLink(destination);
        }
      });
      if (destination !== null) {
        link.href = `#${encodeURIComponent(destination)}`;
      } else {
        // pdf.js only passes on web, mail and telephone addresses.
        link.href = annotation.url ?? "";
        link.target = "_blank";
        link.rel = "noopener noreferrer";
      }
      return link;
    };

    const update = async () => {
      if (running) {
        return;
      }
      running = true;
      while (!closed && nearby && wanted && !upToDate()) {
        const target = wanted;
        try {
          await draw(target);
        } catch (error) {
          if (closed || target.url !== (wanted as typeof target).url) {
            continue;
          }
          if (error instanceof Unavailable) {
            retry ??= setTimeout(() => {
              retry = null;
              void update();
            }, RETRY_MS);
          } else {
            console.warn(`latexd: cannot draw ${target.url}`, error);
            wanted = null;
            host.onFailure(target.url);
          }
          break;
        }
      }
      running = false;
      if (closed || !nearby) {
        release();
      }
    };

    // Canvases are large, so only pages near the visible ones have one.
    const observer = new IntersectionObserver((entries) => {
      nearby = entries[entries.length - 1].isIntersecting;
      if (nearby) {
        void update();
      } else if (!running) {
        release();
      }
    }, { root: host.viewport, rootMargin: NEARBY });
    observer.observe(container);

    return {
      show(url, zoom) {
        if (wanted?.url !== url || wanted.zoom !== zoom) {
          wanted = { url, zoom };
        }
        if (!upToDate()) {
          void update();
        }
      },
      destroy() {
        closed = true;
        observer.disconnect();
        if (retry !== null) {
          clearTimeout(retry);
        }
        if (!running) {
          release();
        }
      }
    };
  };

  const locate = async (pdfUrl: string, destination: string): Promise<PreviewLocation | null> => {
    if (complete?.url !== pdfUrl) {
      void complete?.task.then((task) => task.destroy(), () => {});
      complete = { url: pdfUrl, task: open(pdfUrl) };
    }
    const requested = complete;
    let pdf;
    try {
      pdf = await (await requested.task).promise;
    } catch (error) {
      if (complete === requested) {
        complete = null;
      }
      throw error;
    }
    const target = destination.startsWith("[")
      ? JSON.parse(destination)
      : await pdf.getDestination(destination);
    if (!Array.isArray(target)) {
      return null;
    }
    const index = typeof target[0] === "number" ? target[0] : await pdf.getPageIndex(target[0]);
    const viewport = (await pdf.getPage(index + 1)).getViewport({ scale: 1 });
    const height = target[1]?.name === "XYZ" ? target[3] : target[1]?.name === "FitH" ? target[2] : null;
    const top = typeof height === "number" ? viewport.convertToViewportPoint(0, height)[1] : 0;
    return { page: index + 1, top: Math.max(0, top) };
  };

  return {
    createPage,
    locate,
    destroy() {
      destroyed = true;
      void complete?.task.then((task) => task.destroy(), () => {});
      stopWorker();
    }
  };
}
