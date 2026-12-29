// Draws pages of the daemon that come as PDF files, in a worker with PDFium.
import type { DrawPage, PageDrawing } from "@latexd/viewer-core";

export type PdfPageRequest = { id: number; url: string; scale: number };
export type PdfPageResponse = { id: number } & ({ page: PageDrawing } | { error: string });

type Waiting = { resolve: (page: PageDrawing) => void; reject: (error: Error) => void };
type PageWorker = Pick<Worker, "postMessage" | "terminate" | "onmessage" | "onerror">;

const startWorker = (): PageWorker =>
  new Worker(new URL("./pdf-page.worker.ts", import.meta.url), { type: "module" });

/** The worker starts with the first page, because most daemons send SVG files. */
export function createPdfPageClient(base: string, start = startWorker) {
  const waiting = new Map<number, Waiting>();
  let worker: PageWorker | null = null;
  let last = 0;

  const fail = (message: string) => {
    worker?.terminate();
    worker = null;
    for (const { reject } of waiting.values()) reject(new Error(message));
    waiting.clear();
  };
  const running = () => {
    if (worker) return worker;
    worker = start();
    worker.onmessage = ({ data }: MessageEvent<PdfPageResponse>) => {
      const request = waiting.get(data.id);
      waiting.delete(data.id);
      if ("page" in data) request?.resolve(data.page);
      else request?.reject(new Error(data.error));
    };
    worker.onerror = () => fail("The worker for PDF pages has failed");
    return worker;
  };
  const draw: DrawPage = (pdfUrl, scale) => new Promise((resolve, reject) => {
    const id = ++last;
    waiting.set(id, { resolve, reject });
    running().postMessage({ id, url: new URL(pdfUrl, base).href, scale });
  });
  return { draw, destroy: () => fail("The viewer was closed") };
}
