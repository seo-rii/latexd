// Runs the engine worker for the viewer.
import { WASI_COMPILE_TIMEOUT_MS } from "./browser-compiler-protocol.ts";
import type {
  EngineBuild, EngineDrawing, EngineRequest, EngineResponse, EngineSourceMap
} from "./tex-engine-protocol.ts";
import type { TexFileIndex } from "./tex-files.ts";

export interface EngineWorkerHandle {
  onmessage: ((event: MessageEvent<EngineResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  onmessageerror: ((event: MessageEvent) => void) | null;
  postMessage(message: EngineRequest, transfer: Transferable[]): void;
  terminate(): void;
}

export type EngineAssets = { module: WebAssembly.Module; index: TexFileIndex; filesUrl: string };

export type EngineTimes = {
  // A build may take this long.
  timeoutMs: number;
  // A build that newer text has made useless is still shown if it ends within this time.
  abandonAfterMs: number;
  // An abandoned build stops at its next page. A worker that does not answer for this
  // time, for example in an endless macro, is replaced.
  silenceMs: number;
};

const DEFAULT_TIMES: EngineTimes = {
  timeoutMs: WASI_COMPILE_TIMEOUT_MS, abandonAfterMs: 1000, silenceMs: 3000
};

type Pending = { resolve(value: unknown): void; reject(error: Error): void };
type Running = {
  id: number;
  started: number;
  timeout: ReturnType<typeof setTimeout>;
  superseded?: ReturnType<typeof setTimeout>;
  ended: Promise<void>;
  end(): void;
};

const abortError = () => new DOMException("The compilation was abandoned", "AbortError");

/**
 * Keeps one worker with one engine instance alive, because an edit is only fast when
 * the snapshots of the last build are still there. Newer text therefore does not end
 * the worker at once, as it does for the one-shot compiler.
 */
export class TexEngineClient {
  private worker: EngineWorkerHandle | null = null;
  private serial = 0;
  private compiles = 0;
  private readonly pending = new Map<number, Pending>();
  private build: Running | null = null;
  private lastSign = 0;
  private disposed = false;
  private fresh = false;
  // What the present worker knows of the project.
  private sent = new Map<string, Uint8Array>();
  // Compressed TeX files that any worker has loaded.
  private readonly texFiles = new Map<string, Uint8Array>();
  private readonly times: EngineTimes;

  constructor(
    private readonly createWorker: () => EngineWorkerHandle,
    private readonly loadAssets: () => Promise<EngineAssets>,
    times: Partial<EngineTimes> = {}
  ) {
    this.times = { ...DEFAULT_TIMES, ...times };
  }

  /**
   * Typesets the project. A build that is still running is superseded. Of several
   * callers that wait for its end only the last one gets a build.
   */
  async compile(files: Record<string, Uint8Array>, entry: string): Promise<EngineBuild> {
    const call = ++this.compiles;
    while (this.build && !this.disposed) {
      this.supersede();
      await this.build.ended;
      if (call !== this.compiles) throw abortError();
    }
    if (this.disposed) throw new Error("The browser engine is disposed");
    const worker = this.worker ?? this.start();
    const changed = Object.entries(files).filter(([name, data]) => this.sent.get(name) !== data);
    const removed = [...this.sent.keys()].filter((name) => !Object.hasOwn(files, name));
    this.sent = new Map(Object.entries(files));
    // Copies: the editor keeps the originals.
    const copies = Object.fromEntries(changed.map(([name, data]) => [name, data.slice()]));
    const { fresh } = this;
    this.fresh = false;
    const id = ++this.serial;
    this.build = this.run(id);
    return this.request<EngineBuild>(worker, {
      type: "build", id, entry, files: copies, removed, fresh,
      epochSeconds: Math.floor(Date.now() / 1000)
    }, Object.values(copies).map((data) => data.buffer as ArrayBuffer));
  }

  private run(id: number): Running {
    let end = () => {};
    const ended = new Promise<void>((resolve) => { end = resolve; });
    const timeout = setTimeout(() => this.stop(
      new Error(`Browser compilation timed out after ${this.times.timeoutMs} ms`)
    ), this.times.timeoutMs);
    return { id, started: performance.now(), timeout, ended, end };
  }

  /** The next build is of another project. It must not find files like `main.aux`. */
  startAfresh() {
    this.fresh = true;
  }

  /** The text has changed: the running build is of little use now. */
  supersede() {
    const { build } = this;
    if (!build || build.superseded) return;
    const left = build.started + this.times.abandonAfterMs - performance.now();
    build.superseded = setTimeout(() => this.abandon(build), Math.max(0, left));
  }

  draw(page: string, width: number) {
    return this.ask<EngineDrawing>({ type: "draw", id: ++this.serial, page, width });
  }

  sourceMap(page: string) {
    return this.ask<EngineSourceMap>({ type: "source", id: ++this.serial, page });
  }

  /** The PDF file of the last build. */
  documentFile() {
    return this.ask<Uint8Array>({ type: "document", id: ++this.serial });
  }

  dispose() {
    this.disposed = true;
    this.stop(abortError());
    this.texFiles.clear();
  }

  private ask<T>(request: EngineRequest & { id: number }) {
    if (!this.worker) return Promise.reject(new Error("The document must be compiled first"));
    return this.request<T>(this.worker, request, []);
  }

  private request<T>(
    worker: EngineWorkerHandle, request: EngineRequest & { id: number }, transfer: Transferable[]
  ) {
    return new Promise<T>((resolve, reject) => {
      this.pending.set(request.id, { resolve: resolve as Pending["resolve"], reject });
      worker.postMessage(request, transfer);
    });
  }

  private start() {
    const worker = this.createWorker();
    this.worker = worker;
    this.lastSign = performance.now();
    worker.onmessage = ({ data }) => {
      if (worker === this.worker) this.receive(data);
    };
    worker.onerror = (event) => {
      event.preventDefault();
      if (worker === this.worker) this.stop(new Error(event.message || "The engine worker crashed"));
    };
    worker.onmessageerror = () => {
      if (worker === this.worker) this.stop(new Error("The engine response could not be decoded"));
    };
    void this.loadAssets().then((assets) => {
      if (worker !== this.worker) return;
      worker.postMessage({ type: "initialize", ...assets, cached: this.texFiles }, []);
    }, (error) => {
      if (worker === this.worker) this.stop(error instanceof Error ? error : new Error(String(error)));
    });
    return worker;
  }

  private receive(message: EngineResponse) {
    this.lastSign = performance.now();
    switch (message.type) {
      case "progress":
        return;
      case "file":
        this.texFiles.set(message.digest, message.data);
        return;
      case "failed":
        this.settle(message.id)?.reject(new Error(message.error));
        return;
      case "abandoned":
        this.settle(message.id)?.reject(abortError());
        return;
      case "built":
        this.settle(message.id)?.resolve(message.build);
        return;
      case "drawn": {
        const pending = this.settle(message.id);
        if (pending) pending.resolve(message.drawing);
        else message.drawing.bitmap.close();
        return;
      }
      case "source":
        this.settle(message.id)?.resolve(message.map);
        return;
      case "document":
        this.settle(message.id)?.resolve(message.data);
    }
  }

  private settle(id: number) {
    if (this.build?.id === id) this.endBuild();
    const pending = this.pending.get(id);
    this.pending.delete(id);
    return pending;
  }

  private endBuild() {
    const { build } = this;
    if (!build) return;
    this.build = null;
    clearTimeout(build.timeout);
    clearTimeout(build.superseded);
    build.end();
  }

  /** The worker answers every request to stop, but not while the engine is in a page. */
  private abandon(build: Running, asked?: number) {
    if (asked !== undefined && this.lastSign < asked) {
      this.stop(abortError());
      return;
    }
    this.worker?.postMessage({ type: "abandon", id: build.id }, []);
    const now = performance.now();
    build.superseded = setTimeout(() => this.abandon(build, now), this.times.silenceMs);
  }

  /** Ends the worker. The next build starts another one with the same TeX files. */
  private stop(error: Error) {
    const { worker } = this;
    this.worker = null;
    this.sent.clear();
    this.endBuild();
    if (worker) {
      worker.onmessage = worker.onerror = worker.onmessageerror = null;
      worker.terminate();
    }
    const pending = [...this.pending.values()];
    this.pending.clear();
    for (const { reject } of pending) reject(error);
  }
}
