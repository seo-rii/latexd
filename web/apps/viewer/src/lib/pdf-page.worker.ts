import { drawPdfPage } from "./pdf-page.worker-lib";
import type { PdfPageRequest, PdfPageResponse } from "./pdf-page-client";

// See browser-compiler.worker.ts for the reason of this type.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<PdfPageRequest>) => void) | null;
  postMessage(message: PdfPageResponse, transfer?: Transferable[]): void;
};
// Like the SVG pages of the daemon and its source positions.
const CSS_PIXELS_PER_POINT = 1;

scope.onmessage = async ({ data: { id, url, scale } }) => {
  try {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const bytes = new Uint8Array(await response.arrayBuffer());
    const drawing = await drawPdfPage(bytes, (points) => points * CSS_PIXELS_PER_POINT * scale);
    const page = {
      ...drawing,
      width: drawing.width * CSS_PIXELS_PER_POINT,
      height: drawing.height * CSS_PIXELS_PER_POINT
    };
    scope.postMessage({ id, page }, [page.bitmap]);
  } catch (error) {
    scope.postMessage({ id, error: error instanceof Error ? error.message : String(error) });
  }
};
