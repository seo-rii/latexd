import { TexEngineInstance } from "./tex-engine-instance";
import type { EngineRequest, EngineResponse } from "./tex-engine-protocol";
import { TexEngineWorker } from "./tex-engine-worker";

// See browser-compiler.worker.ts for the reason of this type.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<EngineRequest>) => void) | null;
  postMessage(message: EngineResponse, transfer?: Transferable[]): void;
};

const worker = new TexEngineWorker({
  start: (module, host) => TexEngineInstance.start(module, host),
  async bibliography(control, project) {
    try {
      const { makeBibliography } = await import("./biblatex");
      return await makeBibliography(control, project);
    } catch {
      // Keep the engine's diagnostic asking for the finished .bbl.
      return null;
    }
  },
  async fetchFile(url) {
    const response = await fetch(url, { signal: AbortSignal.timeout(120_000) });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return new Uint8Array(await response.arrayBuffer());
  },
  // The engine can not wait for a promise. Only workers may do this.
  readFile(url) {
    const request = new XMLHttpRequest();
    request.open("GET", url, false);
    request.responseType = "arraybuffer";
    request.send();
    if (request.status !== 200) throw new Error(`HTTP ${request.status}`);
    return new Uint8Array(request.response as ArrayBuffer);
  },
  async draw(pdf, width) {
    const { drawPdfPage } = await import("./pdf-page.worker-lib");
    const { bitmap, text } = await drawPdfPage(pdf, () => width);
    return { bitmap, text };
  },
  post: (message, transfer) => scope.postMessage(message, transfer),
  now: () => performance.now(),
  nextTask: () => new Promise((resolve) => setTimeout(resolve, 0))
});

scope.onmessage = ({ data }) => worker.handle(data);
