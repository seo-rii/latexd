import { CompileFailure, runBrowserCompiler } from "./browser-compiler-runtime";
import { encodePages } from "./browser-compiler-protocol";
import type { BrowserWorkerMessage, BrowserCompileResponse } from "./browser-compiler-protocol";

// Keep DOM and WebWorker global declarations separate without adding the
// conflicting webworker lib to the Svelte app's TypeScript compilation.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<BrowserWorkerMessage>) => void) | null;
  postMessage(message: BrowserCompileResponse, transfer?: Transferable[]): void;
};

let initialize: (module: WebAssembly.Module) => void;
const ready = new Promise<WebAssembly.Module>((resolve) => { initialize = resolve; });
scope.onmessage = async ({ data }) => {
  if (data.type === "initialize") {
    initialize(data.module);
    return;
  }
  const { requestId, revision, files, entry } = data;
  try {
    const result = await runBrowserCompiler(files, entry, revision, await ready);
    const encoded = data.reuseImmutablePages ? encodePages(result) : null;
    scope.postMessage(
      encoded
        ? { type: "encoded", requestId, revision, result: encoded }
        : { type: "compiled", requestId, revision, result },
      [result.pdf.buffer as ArrayBuffer]
    );
  } catch (error) {
    scope.postMessage({
      type: "failed", requestId, revision,
      error: error instanceof Error ? error.message : String(error),
      fatal: !(error instanceof CompileFailure)
    });
  }
};
