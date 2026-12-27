// Keep only the immutable compiled code for the lifetime of this document.
// Terminating a worker must never cancel a download needed by the next edit.
export function createModuleLoader(url: string, gzip: boolean) {
  let pending: Promise<WebAssembly.Module> | undefined;
  async function load() {
    const start = performance.now();
    const response = await fetch(url, { signal: AbortSignal.timeout(120_000) });
    if (!response.ok || !response.body) {
      throw new Error(`Could not load the WASI compiler (HTTP ${response.status})`);
    }
    // Stream directly into the browser's asynchronous compiler. Do not buffer
    // the entire expanded module on the UI thread.
    const bytes = gzip
      ? response.body.pipeThrough(new DecompressionStream("gzip"))
      : response.body;
    const module = await WebAssembly.compileStreaming(new Response(bytes, {
      headers: { "Content-Type": "application/wasm" }
    }));
    performance.measure("latexd:wasi-module", { start });
    return module;
  }
  return () => pending ??= load().catch((error) => {
    pending = undefined;
    throw error;
  });
}
