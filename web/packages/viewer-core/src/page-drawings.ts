// Draws pages that come as PDF files into canvases, as long as they are near the reader.

export interface PageDrawing {
  bitmap: ImageBitmap;
  /** The text of the page, for readers that can not see the picture. */
  text: string;
  /** CSS pixels at a zoom of 100%. */
  width: number;
  height: number;
}

/** `scale` is the number of pixels for one CSS pixel at a zoom of 100%. */
export type DrawPage = (pdfUrl: string, scale: number) => Promise<PageDrawing>;

export interface PageDrawingRequest {
  pageId: string;
  pdfUrl: string;
  canvas: HTMLCanvasElement;
  text: HTMLElement;
  scale: number;
}

type Entry = { drawn: number; wanted: number; failures: number };

const MAX_FAILURES = 2;

export class PageDrawings {
  private entries = new Map<string, Entry>();
  private running = new Set<Promise<void>>();

  constructor(
    private draw: DrawPage,
    /** Called after each drawing and each failure. */
    private onChange: (pageId: string, size: { width: number; height: number } | null) => void
  ) {}

  /** False after repeated failures: the caller has to show the PDF file in another way. */
  canDraw(pageId: string) {
    return (this.entries.get(pageId)?.failures ?? 0) < MAX_FAILURES;
  }

  /** The canvas keeps its old picture until the new one is ready. */
  request({ pageId, pdfUrl, canvas, text, scale }: PageDrawingRequest) {
    const entry = this.entries.get(pageId) ?? { drawn: 0, wanted: 0, failures: 0 };
    if (entry.wanted === scale || !this.canDraw(pageId)) return;
    entry.wanted = scale;
    this.entries.set(pageId, entry);
    const isCurrent = () => this.entries.get(pageId) === entry && entry.wanted === scale;
    const running = this.draw(pdfUrl, scale).then(({ bitmap, text: content, width, height }) => {
      if (!isCurrent()) {
        bitmap.close();
        return;
      }
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      canvas.getContext("bitmaprenderer")?.transferFromImageBitmap(bitmap);
      canvas.dataset.drawn = "true";
      text.textContent = content;
      entry.drawn = scale;
      entry.failures = 0;
      this.onChange(pageId, { width, height });
    }).catch(() => {
      if (!isCurrent()) return;
      entry.wanted = entry.drawn;
      entry.failures += 1;
      this.onChange(pageId, null);
    });
    this.running.add(running);
    void running.finally(() => this.running.delete(running));
  }

  /** Gives up the picture of a page that is far away. */
  release(pageId: string, canvas: HTMLCanvasElement) {
    const entry = this.entries.get(pageId);
    if (!entry || entry.wanted === 0) return;
    entry.drawn = entry.wanted = 0;
    canvas.width = canvas.height = 0;
    delete canvas.dataset.drawn;
  }

  forget(pageId: string) {
    this.entries.delete(pageId);
  }

  /** Resolves when no drawing is running any more. */
  async settled() {
    while (this.running.size) await Promise.all(this.running);
  }
}
