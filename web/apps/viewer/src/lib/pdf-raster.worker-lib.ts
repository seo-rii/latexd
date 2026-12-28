import { PDFiumLibrary } from "@hyzyla/pdfium";
import wasmUrl from "@hyzyla/pdfium/pdfium.wasm?url";
import { rasterSize, type PdfDocumentImages } from "./included-pdf.ts";

// This module is loaded only in the cancellable compiler worker, after an
// executed IncludePdf event. The decoder never receives a URL for the input.
let library: Promise<PDFiumLibrary> | undefined;

export function loadPdfium() {
  return library ??= PDFiumLibrary.init({ wasmUrl });
}

export async function rasterizePdf(bytes: Uint8Array, pagesLeft: number, pixelsLeft: number) {
  const pdfium = await loadPdfium();
  const document = await pdfium.loadDocument(bytes);
  try {
    const count = document.getPageCount();
    if (count < 1 || count > pagesLeft) {
      throw new Error("Included PDF exceeds the page budget or has no pages");
    }
    const result: PdfDocumentImages = [];
    for (let index = 0; index < count; index++) {
      const page = document.getPage(index);
      try {
        const { originalWidth, originalHeight } = page.getOriginalSize();
        const size = rasterSize(originalWidth, originalHeight);
        pixelsLeft -= size.width_px * size.height_px;
        if (pixelsLeft < 0) throw new Error("Included PDFs exceed the raster budget");
        const width = size.width_px;
        const height = size.height_px;
        const image = await page.render({
          width, height, colorSpace: "RGBA", renderFormFields: false, transparent: false
        });
        if (image.width !== width || image.height !== height) {
          throw new Error("Invalid PDF bitmap dimensions");
        }
        const canvas = new OffscreenCanvas(width, height);
        try {
          const context = canvas.getContext("2d", { alpha: false });
          if (!context) throw new Error("Cannot create canvas for PDF conversion");
          const pixels = new ImageData(new Uint8ClampedArray(image.data), width, height);
          context.putImageData(pixels, 0, 0);
          const png = await canvas.convertToBlob({ type: "image/png" });
          result.push({ ...size, bytes: new Uint8Array(await png.arrayBuffer()) });
        } finally {
          canvas.width = canvas.height = 0;
        }
      } finally {
        page.close();
      }
    }
    return result;
  } finally {
    document.destroy();
  }
}
