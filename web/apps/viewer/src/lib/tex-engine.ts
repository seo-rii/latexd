import { base } from "$app/paths";
import { createModuleLoader } from "./browser-compiler-module";
import { TexEngineClient, type EngineAssets } from "./tex-engine-client";
import { parseTexFileIndex } from "./tex-files";

// Both directories are made on demand and are not part of an ordinary build.
const ENGINE_URL = `${base}/tex-engine`;
const FILES_URL = `${base}/texmf`;

async function readIndex(url: string, missing: string) {
  // A new build of the files must be seen without a hard reload.
  const response = await fetch(url, { cache: "no-cache", signal: AbortSignal.timeout(120_000) });
  if (response.status === 404) throw new Error(missing);
  if (!response.ok) throw new Error(`Could not load ${url} (HTTP ${response.status})`);
  return response.text();
}

async function loadAssets(): Promise<EngineAssets> {
  const [engine, files] = await Promise.all([
    readIndex(`${ENGINE_URL}/index.json`,
      "The TeX engine was not built for this viewer. Run `pnpm -C web build:tex-engine`."),
    readIndex(`${FILES_URL}/index.json`,
      "The TeX files were not built for this viewer. Run `pnpm -C web build:tex-files`.")
  ]);
  const { wasm } = JSON.parse(engine) as { wasm: string };
  if (!/^tex-engine-[0-9a-f]{64}\.gzip\.bin$/.test(wasm)) {
    throw new Error("The index of the TeX engine is damaged");
  }
  const loadModule = createModuleLoader(`${ENGINE_URL}/${wasm}`, true);
  return { module: await loadModule(), index: parseTexFileIndex(files), filesUrl: FILES_URL };
}

/** The worker starts with the first compile. */
export function createTexEngine() {
  let assets: Promise<EngineAssets> | undefined;
  return new TexEngineClient(
    () => new Worker(new URL("./tex-engine.worker.ts", import.meta.url), {
      type: "module",
      name: "latexd-tex-engine"
    }),
    // Kept for the workers that follow. A failure is tried again.
    () => assets ??= loadAssets().catch((error) => {
      assets = undefined;
      throw error;
    })
  );
}
