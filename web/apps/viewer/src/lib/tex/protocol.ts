import type { TexMessage } from "./engine.ts";
import type { PagePlace, SourcePlace } from "./synctex.ts";

export type TexResult = {
  pdf: Uint8Array | null;
  log: string;
  messages: TexMessage[];
  /** `line` is where the engine continued, or null when it started from the beginning. */
  runs: { milliseconds: number; line: number | null }[];
  milliseconds: number;
};

export type TexRequest =
  | { type: "open"; assets: string }
  | { type: "build"; id: number; files: Record<string, Uint8Array>; entry: string }
  | { type: "source"; id: number; page: number; x: number; y: number }
  | { type: "place"; id: number; source: SourcePlace };

export type TexResponse =
  | { type: "progress"; loaded: number; total: number }
  /** A pack of packages or fonts is needed that was not loaded yet. */
  | { type: "fetching" }
  | { type: "ready" }
  | { type: "broken"; error: string }
  | { type: "built"; id: number; result: TexResult }
  | { type: "failed"; id: number; error: string }
  | { type: "source"; id: number; source: SourcePlace | null }
  | { type: "place"; id: number; place: PagePlace | null };
