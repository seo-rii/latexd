/** Decides when the finished pages of a running build are worth showing. */
import { SOURCE, type LineStart, type TexInputs } from "./system.ts";

/**
 * Ends the document where the engine is. It writes the finished pages and drops the one that is
 * being filled. The commands of LaTeX for the end of a document do not matter here, and some
 * classes read ahead in `\enddocument`. Open groups and boxes have to be closed first, and
 * unbalanced closing commands are only reported.
 */
const ENDING = new TextEncoder().encode([
  "\\global\\output{\\setbox0\\box255 \\deadcycles0 }",
  "\\ifcsname pgfutil@everybye\\endcsname\\the\\csname pgfutil@everybye\\endcsname\\fi",
  "\\csname @@end\\endcsname",
  "\\endgroup\\egroup\\csname @@end\\endcsname",
  "\\endgroup\\egroup\\endgroup\\egroup\\csname @@end\\endcsname",
  "\\endgroup\\egroup\\endgroup\\egroup\\endgroup\\egroup\\csname @@end\\endcsname",
  ""
].join("\n"));

/** A build that takes no longer than this is only shown at its end. */
export const PATIENCE_MS = 400;
/** Later pages of a long build appear at least this often, if there are any. */
const LONGEST_MS = 1000;
/** A draft stops the build, so it may only take a part of the time. */
const SHARE = 4;

export type Edit = { path: string; end: number };

export class Drafts {
  static readonly ending = ENDING;
  private readonly edits: Edit[];
  private readonly from: number;
  private readonly expected: number | null;
  private pages: number;
  /** The engine has read all edits. */
  reached = false;
  private notBefore: number;

  /** `from` is the time that the build saves by continuing from a checkpoint with `pages`. */
  constructor(edits: Edit[], delay: number, from: number, pages: number, expected: number | null) {
    this.edits = edits;
    this.from = from;
    this.expected = expected;
    this.pages = pages;
    this.notBefore = from + delay;
  }

  /** Whether new pages should be shown now, after `time` of the build. */
  wants({ pages, reads }: Pick<LineStart, "pages" | "reads">, time: number) {
    if (!this.reached) {
      if (this.edits.some(({ path, end }) => !((reads.get(path)?.until ?? -1) >= end))) {
        this.pages = pages;
        return false;
      }
      // The page that is being filled is the last one that can show the edits.
      this.reached = true;
    }
    // A run that is much longer than the last one can take any time.
    const { expected } = this;
    const nearlyDone = expected !== null && time + PATIENCE_MS > expected && time < 1.5 * expected + PATIENCE_MS;
    return pages > this.pages && time >= this.notBefore && !nearlyDone;
  }

  shown(pages: number, time: number, cost: number) {
    this.pages = pages;
    this.notBefore = time + Math.max(Math.min(time - this.from, LONGEST_MS), cost * SHARE);
  }
}

/** The changed files that were read before, with the ends of what changed in their text. */
export function editsOf(before: TexInputs, after: TexInputs, read: ReadonlySet<string>): Edit[] {
  const edits: Edit[] = [];
  for (const path of read) {
    const [old, now] = [before.get(path), after.get(path)];
    if (!old || !now || old === now) {
      continue;
    }
    const shorter = Math.min(old.length, now.length);
    let same = 0;
    while (same < shorter && old[old.length - 1 - same] === now[now.length - 1 - same]) {
      same += 1;
    }
    if (same < Math.max(old.length, now.length)) {
      edits.push({ path, end: SOURCE.test(path) ? now.length - same : 0 });
    }
  }
  return edits;
}
