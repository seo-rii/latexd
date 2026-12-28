import type { BrowserBuildMetadata, BrowserPageDisplayList, BrowserPagesArtifact } from "./browser-artifacts";

export const WASI_COMPILE_TIMEOUT_MS = 120_000;

export type BrowserCompileResult = {
  schema_version: number;
  extracted_text: string;
  event_count: number;
  page_artifact: BrowserPagesArtifact;
  build_metadata: BrowserBuildMetadata;
  diagnostics: string[];
  pdf: Uint8Array;
  // Generated pages are revision-local. They must never become editor inputs.
  generatedImages?: Record<string, Uint8Array>;
};

export type BrowserCompileRequest = {
  type: "compile";
  requestId: number;
  revision: number;
  entry: string;
  files: Record<string, Uint8Array>;
  reuseImmutablePages?: boolean;
};

export type BrowserWorkerMessage =
  | { type: "initialize"; module: WebAssembly.Module }
  | BrowserCompileRequest;

// Complete JSON pages carry all provenance, unlike a paint ID. Keeping the
// payload self-contained also permits cancellation and worker replacement.
export type EncodedResult = Omit<BrowserCompileResult, "page_artifact"> & {
  page_artifact: Omit<BrowserPagesArtifact, "pages"> & { pages: string[] };
};

// Retain at most one revision's pages. Bound the additional string storage
// in UTF-16 code units even when the compiler produces a large document.
const MAX_CACHED_CHARS = 4 * 1024 * 1024;

export function encodePages(result: BrowserCompileResult): EncodedResult | null {
  const artifact = result.page_artifact;
  const pages: string[] = [];
  let chars = 0;
  for (const page of artifact.pages) {
    const json = JSON.stringify(page);
    chars += json.length;
    if (chars > MAX_CACHED_CHARS) return null;
    pages.push(json);
  }
  return { ...result, page_artifact: { ...artifact, pages } };
}

export class BrowserPageDecoder {
  private previous: { json: string; page: BrowserPageDisplayList }[] = [];

  decode(result: EncodedResult): BrowserCompileResult {
    const artifact = result.page_artifact;
    const next = artifact.pages.map((json, index) => {
      const old = this.previous[index];
      return old && old.json === json ? old : { json, page: JSON.parse(json) as BrowserPageDisplayList };
    });
    this.previous = next;
    return { ...result, page_artifact: { ...artifact, pages: next.map((it) => it.page) } };
  }

  clear() {
    this.previous = [];
  }
}

export type BrowserCompileResponse = {
  requestId: number;
  revision: number;
} & (
  | { type: "compiled"; result: BrowserCompileResult }
  | { type: "encoded"; result: EncodedResult }
  // A fatal failure may leave the worker in an unknown state.
  | { type: "failed"; error: string; fatal?: boolean }
);
