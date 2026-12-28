import assert from "node:assert/strict";
import test from "node:test";

import { createPdfPreparer, rasterSize } from "../src/lib/included-pdf.ts";
import type { BrowserAssetManifestEntry } from "../src/lib/browser-artifacts.ts";
import {
  materializeBrowserAssets,
  revokeBrowserAssetUrls
} from "../src/lib/browser-assets.ts";

test("browser assets materialize supported memfs images and diagnose the rest", () => {
  const manifest: BrowserAssetManifestEntry[] = [
    { asset_ref: "figure.png", format: "png", content_hash: "png-hash" },
    { asset_ref: "./icons/diagram.svg", format: "svg" },
    { asset_ref: "paper.pdf", format: "pdf" },
    { asset_ref: "missing.jpg", format: "jpeg" },
    { asset_ref: "../secret.png", format: "png" }
  ];
  const files = {
    "figure.png": new Uint8Array([137, 80, 78, 71]),
    "icons/diagram.svg": new TextEncoder().encode("<svg></svg>"),
    "paper.pdf": new TextEncoder().encode("%PDF-")
  };
  const calls: Array<{ asset_ref: string; mime_type: string; byte_length: number }> = [];

  const result = materializeBrowserAssets(
    manifest,
    files,
    (bytes, mimeType, assetRef) => {
      calls.push({
        asset_ref: assetRef,
        mime_type: mimeType,
        byte_length: bytes.byteLength
      });
      return `blob:${assetRef}`;
    }
  );

  assert.deepEqual(result.urls, {
    "figure.png": "blob:figure.png",
    "./icons/diagram.svg": "blob:./icons/diagram.svg"
  });
  assert.deepEqual(calls, [
    { asset_ref: "figure.png", mime_type: "image/png", byte_length: 4 },
    { asset_ref: "./icons/diagram.svg", mime_type: "image/svg+xml", byte_length: 11 }
  ]);
  assert.deepEqual(result.diagnostics, [
    "browser preview does not decode pdf assets: paper.pdf",
    "browser asset is missing from memfs: missing.jpg",
    "browser asset path is unsafe: ../secret.png"
  ]);
});

test("browser asset cleanup revokes each object URL once", () => {
  const revoked: string[] = [];

  revokeBrowserAssetUrls(
    {
      first: "blob:shared",
      second: "blob:shared",
      third: "blob:third"
    },
    (url) => revoked.push(url)
  );

  assert.deepEqual(revoked, ["blob:shared", "blob:third"]);
});

test("PDF conversion preserves physical sizes and bounds pixel allocation", () => {
  assert.deepEqual(rasterSize(595.28, 841.89), {
    width_pt: 595.28, height_pt: 841.89, width_px: 1191, height_px: 1684
  });
  for (const value of [NaN, Infinity, -1, 0, 2049]) {
    assert.throws(() => rasterSize(value, 1), /dimensions/);
    assert.throws(() => rasterSize(1, value), /dimensions/);
  }
  assert.throws(() => rasterSize(2048, 2048), /budget/);
});

test("PDF assets deduplicate by contents and invalidate on replacement and project changes", async () => {
  let calls = 0;
  const prepare = createPdfPreparer(async bytes => {
    calls++;
    return [{ bytes: bytes.slice(), ...rasterSize(612, 792) }];
  });
  const file = new Uint8Array([1]);
  const files = { "a.pdf": file, "b.pdf": file.slice() };
  const result = await prepare(["a.pdf", "a.pdf", "b.pdf"], files);
  assert.deepEqual(Object.keys(result.pages), ["a.pdf", "b.pdf"]);
  assert.equal(Object.keys(result.images).length, 2);
  assert.equal(calls, 1);
  await prepare(["b.pdf"], files);
  assert.equal(calls, 1);
  files["b.pdf"][0] = 2;
  const changed = await prepare(["b.pdf"], files);
  assert.equal(calls, 2);
  assert.deepEqual(changed.images[changed.pages["b.pdf"][0].asset_ref], new Uint8Array([2]));
  await prepare([], files);
  await prepare(["b.pdf"], files);
  assert.equal(calls, 3);
});

test("PDF preparation rejects unsafe or missing inputs and output collisions", async () => {
  const file = new Uint8Array([7]);
  const prepare = createPdfPreparer(async () => [{ bytes: file, ...rasterSize(100, 100) }]);
  for (const path of ["", "x/../f.pdf", "/p.pdf", "./p.pdf", "c:/p.pdf", "a\\p.pdf", "a//p.pdf"]) {
    await assert.rejects(prepare([path], { [path]: file }), /unsafe/);
  }
  await assert.rejects(prepare(["p.pdf"], {}), /Missing/);
  await assert.rejects(prepare(["p.pdf"], { "p.pdf": new Uint8Array() }), /Empty/);
  for (const path of ["__latexd_pdf_1.png", "__latexd_pdf_1.png/x"]) {
    await assert.rejects(prepare(["p.pdf"], { "p.pdf": file, [path]: file }), /conflicts/);
  }
});

test("PDF budgets also cover cached pages, repeated inputs and retained bytes", async () => {
  const file = new Uint8Array([1]);
  const files = { "a.pdf": file, "b.pdf": file };
  const page = { bytes: file, ...rasterSize(612, 792) };
  const prepare = createPdfPreparer(async () => Array(15).fill(page));
  assert.equal((await prepare(["a.pdf"], files)).pages["a.pdf"].length, 15);
  await assert.rejects(prepare(["a.pdf", "b.pdf"], files), /budget/);
  const tiny = createPdfPreparer(async () => Array(129).fill({ ...rasterSize(1, 1), bytes: file }));
  await assert.rejects(tiny(["a.pdf"], files), /count/);
  let calls = 0;
  const large = createPdfPreparer(async () => {
    calls++;
    return [{ ...page, bytes: new Uint8Array(16 * 1024 * 1024 + 1) }];
  });
  await large(["a.pdf"], files);
  await large(["a.pdf"], files);
  assert.equal(calls, 2);
});
