import { TexEngine } from "./engine.ts";
import { PackedLibrary, type TexIndex } from "./library.ts";
import type { TexRequest, TexResponse } from "./protocol.ts";
import { SyncTex, type PagePlace } from "./synctex.ts";

// The app is compiled with the declarations of a page, which differ from those of a worker.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<TexRequest>) => void) | null;
  postMessage(message: TexResponse, transfer?: Transferable[]): void;
};

type Opened = { engine: TexEngine; prefetch: (files: Record<string, Uint8Array>) => Promise<void> };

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
  const index = await (await fetchAsset(`${assets}/index.json`, () => {})).json() as TexIndex & {
    engine: { name: string; size: number }; bibtex: { name: string }; environment: Record<string, string>;
  };
  const core = index.packs[index.core];
  const total = index.engine.size + core.size;
  let loaded = 0;
  const received = (bytes: number) => {
    loaded += bytes;
    scope.postMessage({ type: "progress", loaded, total });
  };
  const [module, pack] = await Promise.all([
    fetchAsset(`${assets}/${index.engine.name}`, received)
      .then((response) => response.arrayBuffer())
      .then((bytes) => WebAssembly.compile(bytes)),
    fetchAsset(`${assets}/${core.name}`, received).then((response) => response.arrayBuffer())
  ]);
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
  library.add(index.core, new Uint8Array(pack));
  const engine = new TexEngine({
    tex: module,
    bibtex: () => new WebAssembly.Module(fetchNow(index.bibtex.name) as BufferSource),
    library,
    environment: index.environment
  });
  const fetchPack = async (name: string) => {
    fetching();
    return new Uint8Array(await (await fetchAsset(`${assets}/${name}`, () => {})).arrayBuffer());
  };
  return {
    engine,
    // Without it the engine fetches what it needs on its own.
    prefetch: (files) => library.prefetch(files, fetchPack).catch(() => {})
  };
}

type Wanted = { id: number; document: number; files: Record<string, Uint8Array>; entry: string };

async function build({ id, document, files, entry }: Wanted) {
  if (id !== newest) {
    scope.postMessage({ type: "outdated", id });
    return;
  }
  try {
    if (!opened) {
      throw new Error("the engine is not open");
    }
    const { engine, prefetch } = await opened;
    const started = performance.now();
    await prefetch(files);
    const built = await engine.build(files, entry, {
      document,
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
    const { id, document, names, files, entry } = data;
    project = Object.fromEntries(names.map((name) => [name, files[name] ?? project[name]]));
    newest = id;
    const wanted = { id, document, files: project, entry };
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
