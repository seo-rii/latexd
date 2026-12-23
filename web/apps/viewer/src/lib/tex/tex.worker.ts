import { TexEngine } from "./engine.ts";
import { PackedLibrary, type TexIndex } from "./library.ts";
import type { TexRequest, TexResponse } from "./protocol.ts";
import { SyncTex } from "./synctex.ts";

// The app is compiled with the declarations of a page, which differ from those of a worker.
const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<TexRequest>) => void) | null;
  postMessage(message: TexResponse, transfer?: Transferable[]): void;
};

type Opened = { engine: TexEngine; prefetch: (files: Record<string, Uint8Array>) => Promise<void> };

let opened: Promise<Opened> | null = null;
let current: { synctex: Uint8Array | null; parsed: SyncTex | null } = { synctex: null, parsed: null };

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

function synctex() {
  if (!current.parsed && current.synctex) {
    current.parsed = new SyncTex(new TextDecoder().decode(current.synctex));
  }
  return current.parsed;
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
  try {
    if (!opened) {
      throw new Error("the engine is not open");
    }
    const { engine: tex, prefetch } = await opened;
    if (data.type === "build") {
      const started = performance.now();
      await prefetch(data.files);
      const { synctex, ...result } = tex.build(data.files, data.entry);
      current = { synctex, parsed: null };
      scope.postMessage({
        type: "built",
        id: data.id,
        result: { ...result, milliseconds: performance.now() - started }
      }, result.pdf ? [result.pdf.buffer as ArrayBuffer] : []);
    } else if (data.type === "source") {
      const source = synctex()?.source(data) ?? null;
      scope.postMessage({ type: "source", id: data.id, source: source && tex.projectSource(source) });
    } else {
      const source = tex.engineSource(data.source);
      scope.postMessage({ type: "place", id: data.id, place: source && (synctex()?.place(source.file, source.line) ?? null) });
    }
  } catch (error) {
    scope.postMessage({ type: "failed", id: data.id, error: message(error) });
  }
};

function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}
