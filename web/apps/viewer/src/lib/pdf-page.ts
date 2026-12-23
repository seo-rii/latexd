import type { PDFDocumentLoadingTask, PDFPageProxy, PageViewport } from "pdfjs-dist";

type Pdfjs = typeof import("pdfjs-dist");

export type PdfEngine = {
  pdfjs: Pdfjs;
  open: (data: Uint8Array, url?: string) => PDFDocumentLoadingTask;
  destroy: () => void;
};

const MAX_CANVAS_PIXELS = 32_000_000;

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

/** Loads pdf.js and starts its worker. */
export async function loadPdfEngine(): Promise<PdfEngine> {
  const [pdfjs, { default: workerSrc }] = await Promise.all([
    import("pdfjs-dist/legacy/build/pdf.mjs") as Promise<Pdfjs>,
    import("pdfjs-dist/legacy/build/pdf.worker.min.mjs?url")
  ]);
  pdfjs.GlobalWorkerOptions.workerSrc = workerSrc;
  const worker = new pdfjs.PDFWorker();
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
    }),
    destroy: () => worker.destroy()
  };
}

/** Draws a page at `zoom` CSS pixels per point, for a screen with `density` pixels per CSS pixel. */
export async function drawPdfPage(page: PDFPageProxy, zoom: number, density: number) {
  const viewport = page.getViewport({ scale: zoom });
  const canvas = document.createElement("canvas");
  const pixels = Math.min(density, Math.sqrt(MAX_CANVAS_PIXELS / (viewport.width * viewport.height)));
  canvas.width = Math.ceil(viewport.width * pixels);
  canvas.height = Math.ceil(viewport.height * pixels);
  await page.render({
    canvas,
    viewport,
    transform: [canvas.width / viewport.width, 0, 0, canvas.height / viewport.height, 0, 0]
  }).promise;
  return { canvas, viewport };
}

/** Text that can be selected, and links, to be placed over a page that was drawn. */
export async function pdfPageLayers(
  { pdfjs }: PdfEngine,
  page: PDFPageProxy,
  viewport: PageViewport,
  linkElement: (annotation: { url?: string; dest?: unknown }) => HTMLElement | null
) {
  const text = document.createElement("div");
  text.className = "page-pdf__text";
  await new pdfjs.TextLayer({
    textContentSource: page.streamTextContent(),
    container: text,
    viewport
  }).render();
  const layers: HTMLElement[] = [text];
  for (const annotation of await page.getAnnotations()) {
    const link = annotation.subtype === "Link" ? linkElement(annotation) : null;
    if (link) {
      const [x1, y1, x2, y2] = viewport.convertToViewportRectangle(annotation.rect);
      link.className = "page-pdf__link";
      link.style.left = `${(Math.min(x1, x2) / viewport.width) * 100}%`;
      link.style.top = `${(Math.min(y1, y2) / viewport.height) * 100}%`;
      link.style.width = `${(Math.abs(x2 - x1) / viewport.width) * 100}%`;
      link.style.height = `${(Math.abs(y2 - y1) / viewport.height) * 100}%`;
      layers.push(link);
    }
  }
  return layers;
}
