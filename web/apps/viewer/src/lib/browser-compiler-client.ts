import { BrowserPageDecoder, WASI_COMPILE_TIMEOUT_MS } from "./browser-compiler-protocol.ts";
import type {
  BrowserCompileRequest,
  BrowserWorkerMessage,
  BrowserCompileResponse,
  BrowserCompileResult
} from "./browser-compiler-protocol";

export interface BrowserCompilerWorker {
  onmessage: ((event: MessageEvent<BrowserCompileResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  onmessageerror: ((event: MessageEvent) => void) | null;
  postMessage(message: BrowserWorkerMessage, transfer: Transferable[]): void;
  terminate(): void;
}

type Build = {
  request: BrowserCompileRequest;
  resolve: (result: BrowserCompileResult) => void;
  reject: (error: Error) => void;
  cleanup: () => void;
  slow?: boolean;
  timers: ReturnType<typeof setTimeout>[];
};

// A superseded build may run this long in total. The newest request waits for
// it, since stopping the worker costs another start and its raster cache. When
// builds take longer, the wait costs more, so the worker is stopped at once.
const SUPERSEDED_BUILD_LIMIT_MS = 300;

/** Owns one cancellable worker, not a persistent TeX VM or checkpoint session. */
export class BrowserCompilerClient {
  private worker: BrowserCompilerWorker | null = null;
  // The worker has received the compiled module.
  private ready = false;
  // The build in the worker, and the only build with an unsettled promise.
  // They differ while the newest request waits for a superseded build.
  private active: Build | null = null;
  private pending: Build | null = null;
  // The last answered build ran longer than the limit above.
  private slow = false;
  private serial = 0;
  private disposed = false;
  private decoder?: BrowserPageDecoder;

  constructor(
    private readonly createWorker: () => BrowserCompilerWorker,
    private readonly loadModule: () => Promise<WebAssembly.Module>,
    private readonly timeoutMs = WASI_COMPILE_TIMEOUT_MS,
    reuseImmutablePages = false
  ) {
    if (reuseImmutablePages) this.decoder = new BrowserPageDecoder();
  }

  compileSource(source: string, revision = 0, options: { signal?: AbortSignal } = {}) {
    return this.compileProject(
      { "main.tex": new TextEncoder().encode(source) }, "main.tex", revision, options
    );
  }

  compileProject(
    files: Record<string, Uint8Array>,
    entry = "main.tex",
    revision = 0,
    { signal }: { signal?: AbortSignal } = {}
  ): Promise<BrowserCompileResult> {
    if (this.disposed) {
      return Promise.reject(new Error("Browser compiler is disposed"));
    }
    if (signal?.aborted) {
      return Promise.reject(new DOMException("Browser compilation cancelled", "AbortError"));
    }
    if (!Number.isSafeInteger(revision) || revision < 0) {
      return Promise.reject(new Error("Browser compile revision must be a non-negative integer"));
    }
    return new Promise((resolve, reject) => {
      // Transfer dedicated copies: the editor and last-good asset snapshot
      // retain their original buffers even while compilation is cancelled.
      const snapshot = Object.fromEntries(
        Object.entries(files).map(([path, bytes]) => [path, bytes.slice()])
      );
      this.supersede();
      const abort = () => this.cancel();
      signal?.addEventListener("abort", abort, { once: true });
      this.pending = {
        request: {
          type: "compile", requestId: ++this.serial, revision, entry, files: snapshot,
          reuseImmutablePages: !!this.decoder
        },
        resolve,
        reject,
        cleanup: () => signal?.removeEventListener("abort", abort),
        timers: []
      };
      if (!this.active) this.start(this.pending);
    });
  }

  private start(build: Build) {
    this.active = build;
    build.timers.push(setTimeout(() => {
      this.fail(new Error(`Browser compilation timed out after ${this.timeoutMs} ms`));
    }, this.timeoutMs));
    try {
      if (!this.worker) {
        const worker = this.createWorker();
        this.worker = worker;
        worker.onmessage = ({ data }) => {
          const active = this.active;
          // Both the worker generation and request identity must match. A
          // queued response from a terminated worker cannot publish a build.
          if (worker !== this.worker || !active || data.requestId !== active.request.requestId) {
            return;
          }
          if (data.revision !== active.request.revision) {
            this.fail(new Error("Browser compiler returned a different revision"));
            return;
          }
          if (data.type === "failed" && data.fatal) {
            this.fail(new Error(data.error));
            return;
          }
          if (active !== this.pending) {
            // Nobody waits for this result. Run the request that replaced it.
            this.finish(active);
            if (this.pending) this.start(this.pending);
            return;
          }
          if (data.type === "failed") {
            // An error in the project leaves the worker usable.
            this.finish(active);
            this.settle()?.reject(new Error(data.error));
            return;
          }
          if (data.result?.build_metadata?.revision !== active.request.revision) {
            this.fail(new Error("Browser compiler returned invalid build metadata"));
            return;
          }
          let result: BrowserCompileResult;
          if (data.type === "compiled") {
            this.decoder?.clear();
            result = data.result;
          } else if (data.type === "encoded" && this.decoder) {
            try {
              result = this.decoder.decode(data.result);
            } catch {
              this.fail(new Error("Browser compiler returned invalid page data"));
              return;
            }
          } else {
            this.fail(new Error("Browser compiler returned invalid page data"));
            return;
          }
          this.finish(active);
          this.settle()?.resolve(result);
        };
        worker.onerror = (event) => {
          event.preventDefault();
          if (worker === this.worker) {
            this.fail(new Error(event.message || "Browser compiler worker crashed"));
          }
        };
        worker.onmessageerror = () => {
          if (worker === this.worker) {
            this.fail(new Error("Browser compiler response could not be decoded"));
          }
        };
        // Start the worker and the compiler concurrently. Only send the
        // module once per worker, never as part of ordinary edit snapshots.
        void this.initialize(worker);
      }
      this.worker.postMessage(
        build.request,
        Object.values(build.request.files).map((bytes) => bytes.buffer as ArrayBuffer)
      );
      if (this.ready) this.watch(build);
    } catch (error) {
      this.fail(error instanceof Error ? error : new Error(String(error)));
    }
  }

  // Runs from the moment the worker has both the request and the module.
  private watch(build: Build) {
    build.timers.push(setTimeout(() => {
      build.slow = true;
      if (build !== this.pending) this.restart();
    }, SUPERSEDED_BUILD_LIMIT_MS));
  }

  /**
   * Drops the pending request because its result is out of date. The worker
   * survives when the build in it ends soon.
   */
  supersede() {
    // WASI _start is synchronous. A cancel message cannot interrupt it; only
    // terminating the worker can stop an obsolete compile promptly.
    const { active, pending } = this;
    if (active && active === pending && (!this.ready || this.slow || active.slow)) {
      this.stopWorker();
    }
    this.settle()?.reject(new DOMException("Browser compilation superseded", "AbortError"));
  }

  /** Drops the pending request and stops a running build at once. */
  cancel() {
    if (this.active) this.stopWorker();
    this.settle()?.reject(new DOMException("Browser compilation cancelled", "AbortError"));
  }

  dispose() {
    this.disposed = true;
    this.decoder = undefined;
    this.cancel();
    this.stopWorker();
  }

  private fail(error: Error) {
    if (this.active !== this.pending) {
      // A superseded build failed. The request behind it needs a new worker.
      this.restart();
      return;
    }
    this.stopWorker();
    this.settle()?.reject(error);
  }

  private restart() {
    this.stopWorker();
    if (this.pending) this.start(this.pending);
  }

  private finish(build: Build) {
    build.timers.forEach(clearTimeout);
    this.slow = !!build.slow;
    this.active = null;
  }

  private settle() {
    const pending = this.pending;
    this.pending = null;
    pending?.cleanup();
    return pending;
  }

  private async initialize(worker: BrowserCompilerWorker) {
    try {
      const module = await this.loadModule();
      if (this.worker !== worker) return;
      worker.postMessage({ type: "initialize", module }, []);
      this.ready = true;
      if (this.active) this.watch(this.active);
    } catch (error) {
      if (this.worker === worker) {
        this.fail(error instanceof Error ? error : new Error(String(error)));
      }
    }
  }

  private stopWorker() {
    const worker = this.worker;
    this.worker = null;
    this.ready = false;
    this.active?.timers.forEach(clearTimeout);
    this.active = null;
    if (worker) {
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
    }
  }
}
