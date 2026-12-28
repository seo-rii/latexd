type PageSize = {
  width_pt: number;
  height_pt: number;
  width_px: number;
  height_px: number;
};

export type PdfDocumentImages = Array<PageSize & { bytes: Uint8Array }>;
export type IncludedPdfAssets = {
  pages: Record<string, Array<PageSize & { asset_ref: string }>>;
  images: Record<string, Uint8Array>;
};

type Rasterize = (bytes: Uint8Array, pagesLeft: number, pixelsLeft: number) => Promise<PdfDocumentImages>;

// Keep these limits in sync with the WASI manifest validator. PDFium renders
// one opaque bitmap at a time. Points, not raster pixels, determine layout.
export function rasterSize(width: number, height: number): PageSize {
  const w = Math.ceil(width * 2);
  const h = Math.ceil(height * 2);
  if (!(w >= 1 && h >= 1 && w <= 4096 && h <= 4096 && w * h <= 8_000_000)) {
    throw new Error("Included PDF page exceeds the raster budget or has invalid dimensions");
  }
  return { width_pt: width, height_pt: height, width_px: w, height_px: h };
}

// Cache a bounded set of PNGs for just the previous successful preparation.
// Never key by file name alone: an edit may replace a PDF under the same name.
export function createPdfPreparer(rasterize: Rasterize) {
  let previous = new Map<string, PdfDocumentImages>();
  return async (paths: string[], files: Record<string, Uint8Array>) => {
    const next = new Map<string, PdfDocumentImages>();
    const pages: IncludedPdfAssets["pages"] = Object.create(null);
    const images: IncludedPdfAssets["images"] = Object.create(null);
    let pixelsLeft = 32_000_000;
    let pagesLeft = 128;
    let inputBytes = 0;
    let pngBytes = 0;
    let serial = 0;
    const projectNames = paths.length ? new Set(Object.keys(files).map(path => path.split("/", 1)[0])) : null;
    for (const path of new Set(paths)) {
      if (!Object.hasOwn(files, path) || /[:\\\0]/.test(path) ||
          path.split("/").some(part => !part || part === "." || part === "..")) {
        throw new Error("Missing or unsafe included PDF in project");
      }
      const bytes = files[path];
      inputBytes += bytes.byteLength;
      if (!bytes.byteLength || inputBytes > 64 * 1024 * 1024 || pagesLeft === 0) {
        throw new Error("Empty included PDF or project PDF budget exceeded");
      }
      const hash = globalThis.crypto?.subtle
        ? new Uint8Array(await crypto.subtle.digest("SHA-256", bytes as BufferSource)).join("-")
        : null;
      const cached = hash && (next.get(hash) ?? previous.get(hash));
      const document = cached || await rasterize(bytes, pagesLeft, pixelsLeft);
      if (!document.length || document.length > pagesLeft) {
        throw new Error("Invalid included PDF page count");
      }
      pagesLeft -= document.length;
      pages[path] = document.map(({ bytes, ...size }) => {
        pixelsLeft -= size.width_px * size.height_px;
        if (pixelsLeft < 0) throw new Error("Included PDFs exceed the raster budget");
        const ref = "__latexd_pdf_" + (++serial) + ".png";
        if (projectNames?.has(ref)) throw new Error("Generated PDF page conflicts with project file");
        images[ref] = bytes;
        pngBytes += bytes.byteLength;
        return { asset_ref: ref, ...size };
      });
      if (hash && pngBytes <= 16 * 1024 * 1024) next.set(hash, document);
    }
    previous = next;
    return { pages, images };
  };
}
