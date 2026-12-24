/** Relates places on pages to lines of the source, from the SyncTeX file of a build. */
import { resolve } from "./system.ts";

export type SourcePlace = { file: string; line: number };
/** Measured in PDF points from the top left corner of a page. Pages count from one. */
export type PagePlace = { page: number; x: number; y: number; height: number };

/** `line` is the box around it in the same line of text, or the box itself. */
type Box = { file: number; row: number; x: number; y: number; height: number; depth: number; line: number };
type Mark = { file: number; line: number; x: number; y: number; box: number };
type Page = { boxes: Box[]; marks: Mark[] };

const POINTS = 72 / 72.27 / 65536;

export class SyncTex {
  private readonly files = new Map<number, string>();
  private readonly pages = new Map<number, Page>();

  constructor(text: string) {
    let page: Page = { boxes: [], marks: [] };
    let open: number[] = [];
    for (const line of text.split("\n")) {
      const input = /^Input:(\d+):(.*)$/.exec(line);
      if (input) {
        this.files.set(Number(input[1]), resolve(input[2]));
        continue;
      }
      const kind = line[0];
      if (kind === "{") {
        page = { boxes: [], marks: [] };
        open = [];
        this.pages.set(Number(line.slice(1)), page);
      } else if (kind === ")" || kind === "]") {
        open.pop();
      } else if ("([hvxkg$".includes(kind)) {
        const [file, row, x, y, , height, depth] = line.slice(1).split(/[,:]/).map(Number);
        const place = { file, line: row, x: x * POINTS, y: y * POINTS };
        if (kind === "(" || kind === "[") {
          const around = open.at(-1) ?? -1;
          const index = page.boxes.length;
          page.boxes.push({
            file, row, x: place.x, y: place.y, height: height * POINTS, depth: depth * POINTS,
            line: kind === "(" && around >= 0 ? page.boxes[around].line : index
          });
          open.push(kind === "(" ? index : -1);
        } else if (kind !== "h" && kind !== "v") {
          page.marks.push({ ...place, box: open.at(-1) ?? -1 });
        }
      }
    }
  }

  /** The source of what is printed at a place, or null. */
  source({ page, x, y }: { page: number; x: number; y: number }): SourcePlace | null {
    const found = this.pages.get(page);
    if (!found) {
      return null;
    }
    let best: { mark: Mark; distance: number } | null = null;
    for (const mark of found.marks) {
      const box = found.boxes[mark.box];
      if (!box || !this.files.has(mark.file)) {
        continue;
      }
      const above = box.y - box.height - y;
      const below = y - box.y - box.depth;
      // A line above or below only counts when no line is at this height.
      const distance = Math.abs(mark.x - x) + 1000 * Math.max(0, above, below);
      if (!best || distance < best.distance) {
        best = { mark, distance };
      }
    }
    return best && { file: this.files.get(best.mark.file)!, line: best.mark.line };
  }

  /** Where a line of the source is printed. Lines without output take the next one that has some. */
  place(file: string, line: number): PagePlace | null {
    let best: { page: number; mark: Mark; box: Box } | null = null;
    for (const [page, { boxes, marks }] of this.pages) {
      for (const mark of marks) {
        const box = boxes[mark.box];
        if (
          box && mark.line >= line && this.files.get(mark.file) === file
          && (!best || mark.line < best.mark.line)
        ) {
          best = { page, mark, box: boxes[box.line] };
        }
      }
    }
    return best && {
      page: best.page,
      x: best.box.x,
      y: best.box.y - best.box.height,
      height: best.box.height + best.box.depth
    };
  }
}
