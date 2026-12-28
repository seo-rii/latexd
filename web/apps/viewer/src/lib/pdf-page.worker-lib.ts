import { drawingSize } from "./engine-drawing.ts";
import type { EngineDrawing } from "./tex-engine-protocol.ts";
import { loadPdfium } from "./pdf-raster.worker-lib.ts";

/** Draws a PDF file with one page and reads its text. */
export async function drawPdfPage(bytes: Uint8Array, wantedWidth: number): Promise<EngineDrawing> {
  const pdfium = await loadPdfium();
  const document = await pdfium.loadDocument(bytes);
  try {
    const page = document.getPage(0);
    try {
      const { originalWidth, originalHeight } = page.getOriginalSize();
      const image = await page.render({
        ...drawingSize(originalWidth, originalHeight, wantedWidth),
        colorSpace: "RGBA", renderFormFields: false, transparent: false
      });
      const pixels = new ImageData(new Uint8ClampedArray(image.data), image.width, image.height);
      return { bitmap: await createImageBitmap(pixels), text: page.getText() };
    } finally {
      page.close();
    }
  } finally {
    document.destroy();
  }
}
