import type { TexProgram } from "./programs.ts";
import type { TexPreview, TexRequest, TexResponse, TexResult } from "./protocol.ts";
import type { PagePlace, SourcePlace } from "./synctex.ts";

export interface TexWorker {
  onmessage: ((event: MessageEvent<TexResponse>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  postMessage(message: TexRequest, transfer?: Transferable[]): void;
  terminate(): void;
}

type Build = {
  files: Record<string, Uint8Array>;
  entry: string;
  program: TexProgram;
  document: number;
  onDraft?: (draft: TexPreview) => void;
  resolve: (result: TexResult | null) => void;
  reject: (error: Error) => void;
};

/**
 * Runs builds in a worker, which is worth keeping: it has loaded packages, and checkpoints of the
 * document. A newer project is sent at once, and the worker decides whether to finish the old one.
 */
export class TexClient {
  private readonly createWorker: () => TexWorker;
  private readonly assets: string;
  private readonly timeoutMs: number;
  private worker: TexWorker | null = null;
  private ready: Promise<void> | null = null;
  private readonly running = new Map<number, Build>();
  /** Waits for the engine to load. */
  private waiting: Build | null = null;
  private watchdog: ReturnType<typeof setTimeout> | undefined;
  /** The files that the worker has. */
  private sent: Record<string, Uint8Array> = {};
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

  /** Resolves to null when a newer build took the place of this one. */
  build(
    files: Record<string, Uint8Array>, entry: string, program: TexProgram, document = 0,
    onDraft?: (draft: TexPreview) => void
  ): Promise<TexResult | null> {
    return new Promise((resolve, reject) => {
      if (this.closed) {
        reject(new Error("the engine is closed"));
        return;
      }
      this.waiting?.resolve(null);
      this.waiting = { files, entry, program, document, onDraft, resolve, reject };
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
    if (!this.waiting) {
      return;
    }
    try {
      this.ready ??= this.open();
      await this.ready;
    } catch (error) {
      const build = this.waiting;
      this.waiting = null;
      this.stop(error as Error);
      build?.reject(error as Error);
      return;
    }
    const build = this.waiting;
    if (!build || !this.worker) {
      return;
    }
    this.waiting = null;
    const { files, entry, program, document } = build;
    const id = ++this.serial;
    this.running.set(id, build);
    const names = Object.keys(files);
    const changed = names.filter((name) => files[name] !== this.sent[name]);
    this.sent = files;
    this.worker.postMessage({
      type: "build", id, document, names, files: Object.fromEntries(changed.map((name) => [name, files[name]])),
      entry, program
    });
    if (this.running.size === 1) {
      this.watch();
    }
  }

  /** Expects a sign of life from the worker while it has something to build. */
  private watch() {
    clearTimeout(this.watchdog);
    if (this.running.size) {
      this.watchdog = setTimeout(() => {
        this.stop(new Error(`TeX did not finish within ${Math.round(this.timeoutMs / 1000)} seconds.`));
        void this.next();
      }, this.timeoutMs);
    }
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
          this.watch();
        } else if (data.type === "fetching") {
          this.onFetching?.();
        } else if (data.type === "ready") {
          resolve();
        } else if (data.type === "broken") {
          reject(new Error(data.error));
        } else if (data.type === "source" || data.type === "place") {
          this.answer(data.id, data.type === "source" ? data.source : data.place);
        } else if (this.running.has(data.id)) {
          const build = this.running.get(data.id)!;
          if (data.type === "draft") {
            build.onDraft?.(data.draft);
          } else {
            this.running.delete(data.id);
            if (data.type === "failed") {
              build.reject(new Error(data.error));
            } else {
              build.resolve(data.type === "built" ? data.result : null);
            }
          }
          this.watch();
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
    this.sent = {};
    clearTimeout(this.watchdog);
    for (const id of [...this.questions.keys()]) {
      this.answer(id, null);
    }
    const running = [...this.running.values()];
    this.running.clear();
    for (const build of running) {
      build.reject(error);
    }
  }
}
