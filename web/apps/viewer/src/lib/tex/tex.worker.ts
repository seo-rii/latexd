import { TexEngine } from "./engine.ts";
import { usesGhostscript } from "./figures.ts";
import { PackedLibrary, type TexIndex } from "./library.ts";
import { PROGRAMS, usesBiber, type TexProgram } from "./programs.ts";
import type { TexRequest, TexResponse } from "./protocol.ts";
import { SyncTex, type PagePlace } from "./synctex.ts";

// The app is compiled with the declarations of a page, which differ from those of a worker.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<TexRequest>) => void) | null;
  postMessage(message: TexResponse, transfer?: Transferable[]): void;
};

type Opened = {
  engine: TexEngine;
  /** Loads a program with what it needs for every document. */
  load: (program: TexProgram) => Promise<void>;
  prefetch: (files: Record<string, Uint8Array>) => Promise<void>;
};

let opened: Promise<Opened> | null = null;
let project: Record<string, Uint8Array> = {};
let newest = 0;
let queue = Promise.resolve();

/** Relates the first `pages` pages of a build to the source. */
class Places {
  private readonly bytes: Uint8Array | null;
  private parsed: SyncTex | null = null;
  readonly build: number;
  readonly pages: number;

  constructor(build: number, bytes: Uint8Array | null, pages: number) {
    this.build = build;
    this.bytes = bytes;
    this.pages = pages;
  }

  get() {
    if (!this.parsed && this.bytes) {
      this.parsed = new SyncTex(new TextDecoder().decode(this.bytes));
    }
    return this.parsed;
  }
}

/** What is shown. The newest comes first, and a page is that of the first one that has it. */
let layers: Places[] = [];

function show(places: Places) {
  layers = [places, ...layers.filter(({ pages }) => pages > places.pages)];
}

const channel = new MessageChannel();

/** Lets messages that have arrived come in. */
function messagesHandled() {
  return new Promise<void>((resolve) => {
    channel.port1.onmessage = () => resolve();
    channel.port2.postMessage(null);
  });
}

async function fetchAsset(url: string, received: (bytes: number) => void) {
  const response = await fetch(url);
  if (!response.ok || !response.body) {
    throw new Error(`cannot load ${url} (${response.status})`);
  }
  const counted = response.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      received(chunk.length);
      controller.enqueue(chunk);
    }
  }));
  return new Response(counted, { headers: { "content-type": response.headers.get("content-type") ?? "" } });
}

async function open(assets: string): Promise<Opened> {
  const index = await (await fetchAsset(`${assets}/index.json`, () => {})).json() as TexIndex;
  const fetching = () => scope.postMessage({ type: "fetching" });
  const fetchNow = (name: string) => {
    fetching();
    const request = new XMLHttpRequest();
    request.open("GET", `${assets}/${name}`, false);
    request.responseType = "arraybuffer";
    request.send();
    if (request.status !== 200) {
      throw new Error(`cannot load ${name} (${request.status})`);
    }
    return new Uint8Array(request.response as ArrayBuffer);
  };
  const library = new PackedLibrary(index, fetchNow);
  const modules = new Map<string, WebAssembly.Module>();
  let biber: Promise<void> | null = null;
  const prepare = () => {
    biber ??= loadAll(["biber"], index.cores.biber).catch((error) => {
      biber = null;
      throw error;
    });
    return biber;
  };
  const engine = new TexEngine({
    prepare,
    module(name) {
      const module = modules.get(name) ?? new WebAssembly.Module(fetchNow(index.modules[name].name) as BufferSource);
      modules.set(name, module);
      return module;
    },
    library,
    environment: index.environment
  });
  const load = (program: TexProgram) => {
    const { engine: name, converters } = PROGRAMS[program];
    const names = [name, ...converters.map(({ program }) => program)];
    return loadAll(names, [...index.cores[program], ...(names.includes("gs") ? index.cores.gs : [])]);
  };
  const loadAll = async (names: string[], core: number[]) => {
    const programs = names.filter((name) => !modules.has(name));
    const packs = core.filter((pack) => !library.has(pack));
    const total = [...programs.map((name) => index.modules[name]), ...packs.map((pack) => index.packs[pack])]
      .reduce((sum, { size }) => sum + size, 0);
    let loaded = 0;
    const get = async (name: string) => {
      const response = await fetchAsset(`${assets}/${name}`, (bytes) => {
        loaded += bytes;
        scope.postMessage({ type: "progress", loaded, total });
      });
      return new Uint8Array(await response.arrayBuffer());
    };
    await Promise.all([
      ...programs.map(async (name) => {
        modules.set(name, await WebAssembly.compile(await get(index.modules[name].name) as BufferSource));
      }),
      ...packs.map(async (pack) => library.add(pack, await get(index.packs[pack].name)))
    ]);
  };
  const fetchPack = async (name: string) => {
    fetching();
    return new Uint8Array(await (await fetchAsset(`${assets}/${name}`, () => {})).arrayBuffer());
  };
  return {
    engine,
    load,
    // Without it the engine fetches what it needs on its own.
    prefetch: async (files) => {
      if (usesBiber(files)) {
        // It is needed after the first run of TeX.
        void prepare().catch(() => {});
      }
      await Promise.all([
        library.prefetch(files, fetchPack), ...(usesGhostscript(Object.keys(files)) ? [loadAll(["gs"], index.cores.gs)] : [])
      ]).catch(() => {});
    }
  };
}

type Wanted = {
  id: number; document: number; files: Record<string, Uint8Array>; entry: string; program: TexProgram;
};

async function build({ id, document, files, entry, program }: Wanted) {
  if (id !== newest) {
    scope.postMessage({ type: "outdated", id });
    return;
  }
  try {
    if (!opened) {
      throw new Error("the engine is not open");
    }
    const { engine, load, prefetch } = await opened;
    await load(program);
    const started = performance.now();
    await prefetch(files);
    const built = await engine.build(files, entry, {
      document,
      program,
      onDraft: ({ pdf, synctex, pages, complete: all }) => {
        show(new Places(id, synctex, pages));
        scope.postMessage({ type: "draft", id, draft: { pdf, complete: all } }, [pdf.buffer as ArrayBuffer]);
      },
      outdated: async () => {
        await messagesHandled();
        return id !== newest;
      }
    });
    if (!built) {
      scope.postMessage({ type: "outdated", id });
      return;
    }
    const { synctex, ...result } = built;
    show(new Places(id, synctex, Infinity));
    scope.postMessage(
      { type: "built", id, result: { ...result, milliseconds: performance.now() - started } },
      result.pdf ? [result.pdf.buffer as ArrayBuffer] : []
    );
    await engine.record(async () => {
      await messagesHandled();
      return id !== newest;
    }).catch((error) => console.warn("cannot record pictures", error));
  } catch (error) {
    scope.postMessage({ type: "failed", id, error: message(error) });
  }
}

scope.onmessage = async ({ data }) => {
  if (data.type === "open") {
    opened = open(data.assets);
    try {
      await opened;
      scope.postMessage({ type: "ready" });
    } catch (error) {
      scope.postMessage({ type: "broken", error: message(error) });
    }
    return;
  }
  if (data.type === "build") {
    const { id, document, names, files, entry, program } = data;
    project = Object.fromEntries(names.map((name) => [name, files[name] ?? project[name]]));
    newest = id;
    const wanted = { id, document, files: project, entry, program };
    queue = queue.then(() => build(wanted));
    return;
  }
  try {
    const { engine } = await opened!;
    if (data.type === "source") {
      const source = layers.find(({ pages }) => data.page <= pages)?.get()?.source(data) ?? null;
      scope.postMessage({ type: "source", id: data.id, source: source && engine.projectSource(source) });
    } else {
      const source = engine.engineSource(data.source);
      // Older pages can have the line in another place than the newest build.
      const newest = layers.filter(({ build }) => build === layers[0].build);
      let place: PagePlace | null = null;
      for (const places of source ? newest : []) {
        place ??= places.get()?.place(source!.file, source!.line) ?? null;
      }
      scope.postMessage({ type: "place", id: data.id, place });
    }
  } catch (error) {
    scope.postMessage({ type: "failed", id: data.id, error: message(error) });
  }
};

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}
