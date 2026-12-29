// Messages between the viewer and the worker that runs the TeX engine.
import type { TexFileIndex } from "./tex-files.ts";

export type EnginePage = {
  // Digest of the contents, with a number for equal pages.
  id: string;
  // PDF points.
  width: number;
  height: number;
  new: boolean;
};

export type EngineDiagnostic = {
  level: "error" | "warning";
  file: string | null;
  line: number | null;
  message: string;
};

export type EngineReport = {
  paused: boolean;
  pages: EnginePage[];
  diagnostics: EngineDiagnostic[];
  passes: number;
  resumed_pages: number;
  settled: boolean;
  // Private to the engine worker. The control file never goes to the UI.
  biber?: { file: string; control: string; supplied: boolean };
};

export type EngineSourceMap = {
  files: string[];
  // Index in `files`, first byte, end; left, top, right and bottom in PDF points.
  runs: [number, number, number, number, number, number, number][];
};

export type EngineBuild = Omit<EngineReport, "paused" | "biber"> & {
  // True for the first build of an engine instance.
  cold: boolean;
  engineMs: number;
};

export type EngineDrawing = { bitmap: ImageBitmap; text: string };

export type EngineRequest =
  | {
      type: "initialize";
      module: WebAssembly.Module;
      index: TexFileIndex;
      filesUrl: string;
      // What earlier workers have loaded, by digest.
      cached: Map<string, Uint8Array>;
    }
  | {
      type: "build";
      id: number;
      entry: string;
      epochSeconds: number;
      // Files that are new or different since the last request.
      files: Record<string, Uint8Array>;
      removed: string[];
      // Another project: forget what the document has written.
      fresh: boolean;
    }
  // Ends the running build at its next pause.
  | { type: "abandon"; id: number }
  | { type: "draw"; id: number; page: string; width: number }
  | { type: "source"; id: number; page: string }
  | { type: "document"; id: number };

export type EngineResponse =
  | { type: "file"; digest: string; data: Uint8Array }
  // The worker is alive. Sent whenever a build pauses and as the answer to `abandon`.
  | { type: "progress"; id: number }
  | { type: "abandoned"; id: number }
  | { type: "failed"; id: number; error: string }
  | { type: "built"; id: number; build: EngineBuild }
  | { type: "drawn"; id: number; drawing: EngineDrawing }
  | { type: "source"; id: number; map: EngineSourceMap }
  | { type: "document"; id: number; data: Uint8Array };

export function engineDiagnosticText({ file, line, message }: EngineDiagnostic) {
  const place = file ? `${file}:${line === null ? "" : `${line}:`} ` : "";
  return place + message;
}
