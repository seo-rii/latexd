import type { TexRequest, TexResponse, TexResult } from "./protocol.ts";
import type { PagePlace, SourcePlace } from "./synctex.ts";

export interface TexWorker {
  onmessage: ((event: MessageEvent<TexResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  postMessage(message: TexRequest, transfer?: Transferable[]): void;
  terminate(): void;
}

type Project = { files: Record<string, Uint8Array>; entry: string };
type Build = Project & { resolve: (result: TexResult | null) => void; reject: (error: Error) => void };

/**
 * Runs builds in a worker, one at a time.
 *
 * A build cannot be interrupted, and the worker is worth keeping: it has loaded packages, and
 * checkpoints of the document. Therefore a newer project waits, and replaces one that waits.
 */
export class TexClient {
  private readonly createWorker: () => TexWorker;
  private readonly assets: string;
  private readonly timeoutMs: number;
  private worker: TexWorker | null = null;
  private ready: Promise<void> | null = null;
  private running: { id: number; build: Build; timer: ReturnType<typeof setTimeout> } | null = null;
  private waiting: Build | null = null;
  private questions = new Map<number, (answer: any) => void>();
  private serial = 0;
  private closed = false;
  onProgress: ((loaded: number, total: number) => void) | null = null;
  onFetching: (() => void) | null = null;

  constructor(createWorker: () => TexWorker, assets: string, timeoutMs = 60_000) {
    this.createWorker = createWorker;
    this.assets = assets;
    this.timeoutMs = timeoutMs;
  }

  /** Resolves to null when a newer build took the place of this one before it started. */
  build(files: Record<string, Uint8Array>, entry: string): Promise<TexResult | null> {
    return new Promise((resolve, reject) => {
      if (this.closed) {
        reject(new Error("the engine is closed"));
        return;
      }
      this.waiting?.resolve(null);
      this.waiting = { files, entry, resolve, reject };
      void this.next();
    });
  }

  /** The source of what is printed on a page of the last build. */
  source(page: number, x: number, y: number): Promise<SourcePlace | null> {
    return this.ask((id) => ({ type: "source", id, page, x, y }));
  }

  /** Where the last build printed a line of the source. */
  place(source: SourcePlace): Promise<PagePlace | null> {
    return this.ask((id) => ({ type: "place", id, source }));
  }

  destroy() {
    this.closed = true;
    this.stop(new Error("the engine is closed"));
    this.waiting?.resolve(null);
    this.waiting = null;
  }

  private ask<Answer>(question: (id: number) => TexRequest): Promise<Answer | null> {
    if (!this.worker) {
      return Promise.resolve(null);
    }
    const id = ++this.serial;
    return new Promise((resolve) => {
      this.questions.set(id, resolve);
      this.worker!.postMessage(question(id));
    });
  }

  private async next() {
    if (this.running || !this.waiting) {
      return;
    }
    const build = this.waiting;
    this.waiting = null;
    const id = ++this.serial;
    const running = { id, build, timer: undefined as unknown as ReturnType<typeof setTimeout> };
    this.running = running;
    try {
      this.ready ??= this.open();
      await this.ready;
    } catch (error) {
      if (this.running === running) {
        this.stop(error as Error);
        void this.next();
      }
      return;
    }
    if (this.running !== running) {
      return;
    }
    running.timer = setTimeout(() => {
      this.stop(new Error(`TeX did not finish within ${Math.round(this.timeoutMs / 1000)} seconds.`));
      void this.next();
    }, this.timeoutMs);
    this.worker!.postMessage({ type: "build", id, files: build.files, entry: build.entry });
  }

  private open() {
    const worker = this.createWorker();
    this.worker = worker;
    return new Promise<void>((resolve, reject) => {
      worker.onerror = (event) => {
        event.preventDefault();
        const error = new Error(event.message || "The engine stopped unexpectedly.");
        reject(error);
        if (worker === this.worker) {
          this.stop(error);
          void this.next();
        }
      };
      worker.onmessage = ({ data }) => {
        if (data.type === "progress") {
          this.onProgress?.(data.loaded, data.total);
        } else if (data.type === "fetching") {
          this.onFetching?.();
        } else if (data.type === "ready") {
          resolve();
        } else if (data.type === "broken") {
          reject(new Error(data.error));
        } else if (data.type === "source" || data.type === "place") {
          this.answer(data.id, data.type === "source" ? data.source : data.place);
        } else if (data.id === this.running?.id) {
          const { build, timer } = this.running;
          clearTimeout(timer);
          this.running = null;
          if (data.type === "built") {
            build.resolve(data.result);
          } else {
            build.reject(new Error(data.error));
          }
          void this.next();
        } else if (data.type === "failed") {
          this.answer(data.id, null);
        }
      };
      worker.postMessage({ type: "open", assets: this.assets });
    });
  }

  private answer(id: number, value: unknown) {
    this.questions.get(id)?.(value);
    this.questions.delete(id);
  }

  /** Gives up the worker. The next build starts a new one. */
  private stop(error: Error) {
    if (this.worker) {
      this.worker.onmessage = null;
      this.worker.onerror = null;
      this.worker.terminate();
      this.worker = null;
    }
    this.ready = null;
    for (const id of [...this.questions.keys()]) {
      this.answer(id, null);
    }
    const running = this.running;
    this.running = null;
    if (running) {
      clearTimeout(running.timer);
      running.build.reject(error);
    }
  }
}
