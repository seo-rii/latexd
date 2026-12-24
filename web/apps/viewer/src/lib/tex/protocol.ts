import type { TexDraft, TexMessage } from "./engine.ts";
import type { TexProgram } from "./programs.ts";
import type { PagePlace, SourcePlace } from "./synctex.ts";

export type TexResult = {
  pdf: Uint8Array | null;
  log: string;
  messages: TexMessage[];
  /** `line` is where the engine continued, or null when it started from the beginning. */
  runs: { milliseconds: number; line: number | null }[];
  milliseconds: number;
};

export type TexPreview = Pick<TexDraft, "pdf" | "complete">;

export type TexRequest =
  | { type: "open"; assets: string }
  /** `names` are all files of the project, and `files` those that differ from the last request. */
  | {
    type: "build"; id: number; document: number; names: string[]; files: Record<string, Uint8Array>; entry: string;
    program: TexProgram;
  }
  | { type: "source"; id: number; page: number; x: number; y: number }
  | { type: "place"; id: number; source: SourcePlace };

export type TexResponse =
  /** The program that a document needs is loaded for the first time. */
  | { type: "progress"; loaded: number; total: number }
  /** A pack of packages or fonts is needed that was not loaded yet. */
  | { type: "fetching" }
  | { type: "ready" }
  | { type: "broken"; error: string }
  /** Pages of a build that goes on. */
  | { type: "draft"; id: number; draft: TexPreview }
  | { type: "built"; id: number; result: TexResult }
  /** The build was stopped because a newer one was asked for. */
  | { type: "outdated"; id: number }
  | { type: "failed"; id: number; error: string }
  | { type: "source"; id: number; source: SourcePlace | null }
  | { type: "place"; id: number; place: PagePlace | null };
