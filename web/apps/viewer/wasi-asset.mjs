import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

// Static hosts need not compress .wasm or set Content-Encoding. Use a
// content-addressed binary file so caches never pair new JS with old code.
export function prepareWasiAsset(path = new URL("./static/wasi/latexd-wasi.wasm", import.meta.url)) {
  if (!existsSync(path)) return null;
  const wasm = readFileSync(path);
  const sha = createHash("sha256").update(wasm).digest("hex");
  return {
    fileName: `wasi/latexd-wasi-${sha}.gzip.bin`,
    gzip: () => gzipSync(wasm, { level: 9 })
  };
}
