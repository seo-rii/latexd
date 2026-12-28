import {
  ConsoleStdout,
  Directory,
  File,
  OpenFile,
  PreopenDirectory,
  WASI,
  type Inode
} from "@bjorn3/browser_wasi_shim";
import {
  type BrowserBuildMetadata,
  type BrowserPagesArtifact,
  validateBrowserArtifacts
} from "./browser-artifacts";

import type { BrowserCompileResult } from "./browser-compiler-protocol";

import { createPdfPreparer, type IncludedPdfAssets } from "./included-pdf";

const preparePdfs = createPdfPreparer(async (bytes, pages, pixels) => {
  const { rasterizePdf } = await import("./pdf-raster.worker-lib");
  return rasterizePdf(bytes, pages, pixels);
});

/** The compiler ran to its end and rejected the project. */
export class CompileFailure extends Error {}

type WasiResponse = {
  included_pdfs?: string[];
  schema_version: number;
  success: boolean;
  extracted_text: string;
  event_count: number;
  page_count: number;
  diagnostics: string[];
  error: string | null;
};

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function addFile(root: Directory, path: string, file: File) {
  const parts = path.split("/").filter(Boolean);
  let directory = root;
  for (const part of parts.slice(0, -1)) {
    const existing = directory.contents.get(part);
    if (existing instanceof Directory) {
      directory = existing;
      continue;
    }
    const child = new Directory(new Map());
    directory.contents.set(part, child);
    directory = child;
  }
  directory.contents.set(parts.at(-1) ?? path, file);
}

export async function runBrowserCompiler(
  files: Record<string, Uint8Array>,
  entry = "main.tex",
  revision: number,
  module: WebAssembly.Module
): Promise<BrowserCompileResult> {
  const first = await runPass(files, entry, revision, module);
  if (!("included_pdfs" in first)) {
    await preparePdfs([], files);
    return first;
  }

  // Only execution decides which PDFs to open, including inside macros and
  // input files. The provisional result is never published to the viewer.
  const assets = await preparePdfs(first.included_pdfs, files);
  const result = await runPass(files, entry, revision, module, assets);
  if ("included_pdfs" in result) throw new Error("Unresolved included PDF");
  // The source cache stays in the worker. Clone only sheets actually
  // referenced by this revision, without transferring cached buffers.
  const generatedImages: Record<string, Uint8Array> = Object.create(null);
  for (const { asset_ref } of result.page_artifact.assets) {
    if (Object.hasOwn(assets.images, asset_ref)) generatedImages[asset_ref] = assets.images[asset_ref];
  }
  return { ...result, generatedImages };
}

async function runPass(
  files: Record<string, Uint8Array>,
  entry: string,
  revision: number,
  module: WebAssembly.Module,
  assets?: IncludedPdfAssets
): Promise<BrowserCompileResult | { included_pdfs: string[] }> {
  const root = new Directory(new Map<string, Inode>());
  for (const [path, bytes] of Object.entries(files)) {
    addFile(root, path, new File(bytes, { readonly: true }));
  }
  for (const [path, bytes] of Object.entries(assets?.images ?? {})) {
    addFile(root, path, new File(bytes, { readonly: true }));
  }
  const outputJson = new File([]);
  const outputPdf = new File([]);
  const pagesJson = new File([]);
  const buildMetaJson = new File([]);
  addFile(root, "request.json", new File(encoder.encode(JSON.stringify({
    revision,
    entry,
    files: Object.keys(files),
    pdf_pages: assets?.pages
  })), { readonly: true }));
  addFile(root, "output.json", outputJson);
  addFile(root, "output.pdf", outputPdf);
  addFile(root, "pages.json", pagesJson);
  addFile(root, "build-meta.json", buildMetaJson);

  const stderr: string[] = [];
  const wasi = new WASI(
    ["latexd-wasi"],
    [],
    [
      new OpenFile(new File([])),
      ConsoleStdout.lineBuffered(() => {}),
      ConsoleStdout.lineBuffered((line) => stderr.push(line)),
      new PreopenDirectory("/workspace", root.contents)
    ]
  );
  const instance = await WebAssembly.instantiate(module, {
    wasi_snapshot_preview1: wasi.wasiImport
  });
  wasi.start(instance as WebAssembly.Instance & {
    exports: { memory: WebAssembly.Memory; _start: () => unknown };
  });
  const response = JSON.parse(decoder.decode(outputJson.data)) as WasiResponse;
  if (!response.success) {
    throw new CompileFailure(response.error || stderr.join("\n") || "WASI compilation failed");
  }
  if (!assets && response.included_pdfs?.length) {
    return { included_pdfs: response.included_pdfs };
  }
  const pageArtifact = JSON.parse(decoder.decode(pagesJson.data)) as BrowserPagesArtifact;
  const buildMetadata = JSON.parse(decoder.decode(buildMetaJson.data)) as BrowserBuildMetadata;
  validateBrowserArtifacts(pageArtifact, buildMetadata, {
    revision,
    page_count: response.page_count,
    event_count: response.event_count,
    diagnostic_count: response.diagnostics.length
  });
  return {
    schema_version: response.schema_version,
    extracted_text: response.extracted_text,
    event_count: response.event_count,
    page_artifact: pageArtifact,
    build_metadata: buildMetadata,
    diagnostics: [...response.diagnostics, ...stderr],
    pdf: outputPdf.data.slice()
  };
}
