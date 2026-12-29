// The work of the engine worker, without the browser APIs around it.
import {
  TexEngineCrash, TexFileError,
  type TexEngineHost, type TexEngineInstance
} from "./tex-engine-instance.ts";
import {
  engineDiagnosticText,
  type EngineDrawing, type EngineReport, type EngineRequest, type EngineResponse
} from "./tex-engine-protocol.ts";
import { findTexFile, texFileUrl, type TexFileIndex } from "./tex-files.ts";

// A build returns to the event loop after this time, at the end of a page.
const SLICE_MS = 200;

type Instance = Pick<TexEngineInstance, "formatKey" | "open" | "setFile" | "removeFile"
  | "build" | "pageFiles" | "sourceMap" | "documentFile">;

export type EngineWorkerServices = {
  start(module: WebAssembly.Module, host: TexEngineHost): Promise<Instance>;
  bibliography(control: string, project: ReadonlyMap<string, Uint8Array>): Promise<Uint8Array | null>;
  fetchFile(url: string): Promise<Uint8Array>;
  // Returns when the file is there, not earlier.
  readFile(url: string): Uint8Array;
  draw(pdf: Uint8Array, width: number): Promise<EngineDrawing>;
  post(message: EngineResponse, transfer?: Transferable[]): void;
  now(): number;
  // Lets the messages that have arrived be handled.
  nextTask(): Promise<void>;
};

type BuildRequest = Extract<EngineRequest, { type: "build" }>;
type InitializeRequest = Extract<EngineRequest, { type: "initialize" }>;

export class TexEngineWorker {
  private module!: WebAssembly.Module;
  private index!: TexFileIndex;
  private filesUrl = "";
  private setInitialized!: () => void;
  // Requests may arrive before the engine itself.
  private readonly initialized = new Promise<void>((resolve) => { this.setInitialized = resolve; });
  private firstFiles: Promise<void> | null = null;
  // Compressed TeX files by digest.
  private readonly texFiles = new Map<string, Uint8Array>();
  private readonly project = new Map<string, Uint8Array>();
  private fonts: import("./metafont-project.ts").MetafontProject | null = null;
  private refreshFonts = false;
  private revision = 0;
  // A derived file exists only in the current WASI instance, never in the project.
  private bibliography: string | null = null;

  private instance: Instance | null = null;
  // The document that the instance has open.
  private entry: string | null = null;
  private builds: Promise<void> = Promise.resolve();
  private sliceEnd = 0;
  private abandoned = 0;

  // The pages of the last build. The PDF file of a page is made when it is first
  // drawn. From then on it can be drawn while the engine is busy.
  private pages = new Map<string, Uint8Array | null>();
  // False during a build, and after an abandoned one: the engine stands in the middle
  // of a document then. The client always sends another build after that.
  private complete = true;
  private waiting: (() => void)[] = [];

  constructor(private readonly services: EngineWorkerServices) {}

  handle(request: EngineRequest) {
    switch (request.type) {
      case "initialize":
        this.initialize(request);
        return;
      case "abandon":
        this.abandoned = request.id;
        this.services.post({ type: "progress", id: request.id });
        return;
      case "build":
        this.changeProject(request);
        this.builds = this.builds.then(() => this.answer(request, () => this.build(request)));
        return;
      case "draw":
        void this.answer(request, async () => {
          const drawing = await this.services.draw(await this.pageFile(request.page), request.width);
          this.services.post({ type: "drawn", id: request.id, drawing }, [drawing.bitmap]);
        });
        return;
      case "source":
        void this.answer(request, async () => {
          const map = await this.whenComplete((engine) => engine.sourceMap(request.page));
          this.services.post({ type: "source", id: request.id, map });
        });
        return;
      case "document":
        void this.answer(request, async () => {
          const data = await this.whenComplete((engine) => engine.documentFile());
          this.services.post({ type: "document", id: request.id, data }, [data.buffer as ArrayBuffer]);
        });
    }
  }

  private async answer({ id }: { id: number }, work: () => Promise<void>) {
    try {
      await work();
    } catch (error) {
      if (error instanceof TexEngineCrash) this.dropInstance();
      this.services.post({
        type: "failed", id, error: error instanceof Error ? error.message : String(error)
      });
    }
  }

  // --- TeX files ---

  private initialize({ module, index, filesUrl, cached }: InitializeRequest) {
    this.module = module;
    this.index = index;
    this.filesUrl = filesUrl;
    for (const [digest, data] of cached) this.texFiles.set(digest, data);
    this.setInitialized();
    this.loadFirstFiles().catch(() => {}); // The first build reports it.
  }

  /** A build after a failure tries again. */
  private loadFirstFiles() {
    return this.firstFiles ??= this.fetchFirstFiles().catch((error) => {
      this.firstFiles = null;
      const reason = error instanceof Error ? error.message : String(error);
      throw new Error(`Could not load the LaTeX format: ${reason}`);
    });
  }

  private async fetchFirstFiles() {
    const load = async (digest: string) => {
      if (this.texFiles.has(digest)) return;
      this.keep(digest, await this.services.fetchFile(texFileUrl(this.filesUrl, digest)));
    };
    // A file that fails here is asked for again when the engine needs it.
    const others = this.index.prefetch.map((digest) => load(digest).catch(() => {}));
    await load(this.index.format);
    await Promise.all(others);
  }

  /** The viewer keeps a copy for the worker that takes the place of this one. */
  private keep(digest: string, data: Uint8Array) {
    this.texFiles.set(digest, data);
    this.services.post({ type: "file", digest, data });
  }

  private readonly host: TexEngineHost = {
    find: (kind, name) => {
      const place = findTexFile(this.index, kind, name);
      if (!place) return this.fonts?.find(this.index, kind, name) ?? null;
      let data = this.texFiles.get(place.digest);
      if (!data) {
        try {
          data = this.services.readFile(texFileUrl(this.filesUrl, place.digest));
        } catch (error) {
          const reason = error instanceof Error ? error.message : String(error);
          throw new TexFileError(`Could not load the TeX file ${place.path}: ${reason}`);
        }
        this.keep(place.digest, data);
      }
      return { path: place.path, data };
    },
    shouldPause: () => this.services.now() >= this.sliceEnd
  };

  // --- the engine ---

  private changeProject({ files, removed, fresh }: BuildRequest) {
    this.revision++;
    if ([...removed, ...Object.keys(files)].some(name => /\.(mf|tfm|\d+(pk|gf))$/i.test(name))) {
      // Reopen so the host forgets successful lookups as well as misses.
      this.refreshFonts = true;
      this.fonts = null;
      this.entry = null;
    }
    if (fresh) this.entry = null;
    for (const name of removed) this.project.delete(name);
    for (const [name, data] of Object.entries(files)) this.project.set(name, data);
    const { instance } = this;
    if (!instance) return;
    try {
      // Recompute after any edit. Project files, including a supplied .bbl, win.
      this.removeBibliography(instance);
      for (const name of removed) instance.removeFile(name);
      for (const [name, data] of Object.entries(files)) instance.setFile(name, data);
    } catch {
      // A new instance gets all files and reports what is wrong with them.
      this.dropInstance();
    }
  }

  private dropInstance() {
    this.instance = null;
    this.entry = null;
    this.bibliography = null;
  }

  private removeBibliography(instance: Instance) {
    if (this.bibliography !== null) instance.removeFile(this.bibliography);
    this.bibliography = null;
  }

  /** An instance that has the document open. */
  private async open({ entry, epochSeconds }: BuildRequest) {
    await this.initialized;
    await this.loadFirstFiles();
    if (this.refreshFonts) {
      if (Array.from(this.project.keys()).some(name => /\.mf$/i.test(name))) {
        const { MetafontProject } = await import("./metafont-project.ts");
        this.fonts = new MetafontProject(this.project);
      }
      this.refreshFonts = false;
    }
    if (!this.instance) {
      const instance = await this.services.start(this.module, this.host);
      if (instance.formatKey() !== this.index.format_key) {
        throw new Error("The TeX files were built for another version of the engine; "
          + "run `pnpm -C web build:tex-files` again");
      }
      for (const [name, data] of this.project) instance.setFile(name, data);
      this.instance = instance;
    }
    if (this.entry !== entry) {
      this.entry = null;
      this.instance.open(entry, epochSeconds, this.texFiles.get(this.index.format)!);
      this.entry = entry;
    }
    return this.instance;
  }

  private async build(request: BuildRequest) {
    const { id } = request;
    const cold = this.entry !== request.entry;
    let result: Awaited<ReturnType<TexEngineWorker["run"]>> = null;
    this.complete = false;
    try {
      result = this.abandoned >= id ? null : await this.run(await this.open(request), id);
      if (result) this.keepPages(result.report);
    } catch (error) {
      this.release();
      throw error;
    }
    if (!result) {
      this.services.post({ type: "abandoned", id });
      return;
    }
    const { pages, diagnostics, passes, resumed_pages, settled } = result.report;
    this.services.post({
      type: "built", id,
      build: { pages, diagnostics, passes, resumed_pages, settled, cold, engineMs: result.engineMs }
    });
    this.release();
  }

  /** Null if the build was abandoned. */
  private async run(instance: Instance, id: number) {
    const { now, post, nextTask } = this.services;
    const revision = this.revision;
    let engineMs = 0;
    let passes = 0;
    let generated: EngineReport["biber"];
    let attempted = false;
    for (;;) {
      const start = now();
      this.sliceEnd = start + SLICE_MS;
      const report = instance.build();
      engineMs += now() - start;
      if (!report.paused) {
        const request = report.biber;
        if (generated && (!request?.supplied || request.file !== generated.file
          || request.control !== generated.control)) {
          // The .bbl itself changed the request. Avoid a stale list or a loop.
          this.removeBibliography(instance);
          generated = undefined;
          passes += report.passes;
          continue;
        }
        if (!attempted && request && !request.supplied && report.settled
          && !report.diagnostics.some((d) => d.level === "error")
          && /^[a-zA-Z0-9_-][a-zA-Z0-9_.-]*\.bbl$/.test(request.file)) {
          attempted = true;
          const data = await this.services.bibliography(request.control, this.project);
          if (this.abandoned >= id || this.revision !== revision) return null;
          if (data) {
            instance.setFile(request.file, data);
            this.bibliography = request.file;
            generated = request;
            passes += report.passes;
            continue;
          }
        }
        report.passes += passes;
        return { report, engineMs };
      }
      post({ type: "progress", id });
      await nextTask();
      if (this.abandoned >= id || this.revision !== revision) return null;
    }
  }

  private keepPages({ pages, diagnostics }: EngineReport) {
    if (!pages.length) {
      const reason = diagnostics[0] ? `: ${engineDiagnosticText(diagnostics[0])}` : "";
      throw new Error(`The document has no pages${reason}`);
    }
    const previous = this.pages;
    this.pages = new Map(pages.map(({ id }) => [id, previous.get(id) ?? null]));
  }

  // --- what a finished build is asked for ---

  private release() {
    this.complete = true;
    for (const run of this.waiting.splice(0)) run();
  }

  /** Uses the engine now, or at the end of the build that is under way. */
  private whenComplete<T>(work: (engine: Instance) => T) {
    return new Promise<T>((resolve, reject) => {
      const run = () => {
        try {
          if (!this.instance) throw new Error("The document must be compiled first");
          resolve(work(this.instance));
        } catch (error) {
          reject(error);
        }
      };
      if (this.complete) run();
      else this.waiting.push(run);
    });
  }

  private async pageFile(page: string) {
    return this.pages.get(page) ?? this.whenComplete((engine) => {
      if (!this.pages.has(page)) throw new Error("The page is not there any more");
      const file = this.pages.get(page) ?? engine.pageFiles([page])[0];
      this.pages.set(page, file);
      return file;
    });
  }
}
