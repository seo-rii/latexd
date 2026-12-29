import { PDFiumLibrary } from "@hyzyla/pdfium";
import wasmUrl from "@hyzyla/pdfium/pdfium.wasm?url";
import { drawingSize } from "./engine-drawing.ts";
import type { EngineDrawing } from "./tex-engine-protocol.ts";

let library: Promise<PDFiumLibrary> | undefined;

function loadPdfium() {
  // The worker lives on, so a failed download is tried again.
  return library ??= PDFiumLibrary.init({ wasmUrl }).catch((error) => {
    library = undefined;
    throw error;
  });
}

/** Draws a PDF file with one page and reads its text. `width` gives the width in pixels
 * for a page width in points. */
export async function drawPdfPage(
  bytes: Uint8Array, width: (points: number) => number
): Promise<EngineDrawing & { width: number; height: number }> {
  const pdfium = await loadPdfium();
  const document = await pdfium.loadDocument(bytes);
  try {
    const page = document.getPage(0);
    try {
      const { originalWidth, originalHeight } = page.getOriginalSize();
      const image = await page.render({
        ...drawingSize(originalWidth, originalHeight, width(originalWidth)),
        colorSpace: "RGBA", renderFormFields: false, transparent: false
      });
      const pixels = new ImageData(new Uint8ClampedArray(image.data), image.width, image.height);
      return {
        bitmap: await createImageBitmap(pixels), text: page.getText(),
        width: originalWidth, height: originalHeight
      };
    } finally {
      page.close();
    }
  } finally {
    document.destroy();
  }
}
