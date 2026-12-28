// From a place on a page of the engine to the text that made it.
import { decodeBrowserSource } from "./browser-source.ts";
import { resolveBrowserSourceSelection, type BrowserSourceSelection } from "./display-list-source.ts";
import type { EngineSourceMap } from "./tex-engine-protocol.ts";

// PDF points around a run that still belong to it.
const REACH = 3;

/** The run at a point of the page, or the closest one within reach. */
export function engineRunAt(map: EngineSourceMap, x: number, y: number) {
  let best: { run: EngineSourceMap["runs"][number]; distance: number } | null = null;
  for (const run of map.runs) {
    const [, , , left, top, right, bottom] = run;
    const distance = Math.hypot(
      Math.max(left - x, 0, x - right), Math.max(top - y, 0, y - bottom)
    );
    if (distance <= REACH && (!best || distance < best.distance)) best = { run, distance };
  }
  if (!best) return null;
  const [file, start, end, left, top, right, bottom] = best.run;
  return { file: map.files[file], start, end, left, top, right, bottom };
}

/** The selection for bytes of a file. The editor shows the decoded text of the file. */
export function engineSourceSelection(
  file: string, start: number, end: number, data: Uint8Array | undefined
): BrowserSourceSelection | null {
  if (!data) return null;
  // Offsets in the UTF-8 form of the decoded text. They differ for old encodings.
  const encoder = new TextEncoder();
  const offset = (at: number) => encoder.encode(decodeBrowserSource(data.subarray(0, at))).length;
  return resolveBrowserSourceSelection({
    primary: { kind: "file", path: file, start_utf8: offset(start), end_utf8: offset(end) },
    related: [], expansion_stack: [], generated_by: "tex-engine", expansion_stack_truncated: false
  }, { [file]: decodeBrowserSource(data) });
}
