// Builds the TeX engine for the browser. It is optional: `pnpm build` does not do it.
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(webRoot, "..");
const outputDir = path.join(webRoot, "apps/viewer/static/tex-engine");
const targetDir = path.resolve(process.env.CARGO_TARGET_DIR ?? path.join(repoRoot, "target"));
const artifact = path.join(targetDir, "wasm32-wasip1/release/tex_engine_wasi.wasm");

function run(command, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: "inherit" });
    child.on("error", reject);
    child.on("exit", (code) => code === 0
      ? resolve()
      : reject(new Error(`${path.basename(command)} exited with ${code}`)));
  });
}

await run("cargo", [
  "build", "--locked", "--release",
  "--manifest-path", path.join(repoRoot, "Cargo.toml"),
  "--package", "tex-engine-wasi", "--lib", "--target", "wasm32-wasip1",
  // Level 2 keeps the typesetting loop fast and limits code growth in WASI.
  // Optimize indexing, bibliography and imported graphics for download size.
  "--config", 'profile.release.lto="thin"',
  "--config", 'profile.release.codegen-units=1',
  "--config", 'profile.release.package.tex-engine.opt-level=2',
  "--config", 'profile.release.package.tex-bibtex.opt-level="z"',
  "--config", 'profile.release.package.tex-index.opt-level="z"',
  "--config", 'profile.release.package.lopdf.opt-level="z"',
  "--config", 'profile.release.package.image.opt-level="z"'
]);
await rm(outputDir, { recursive: true, force: true });
await mkdir(outputDir, { recursive: true });
await run(process.execPath, [
  path.join(webRoot, "scripts/report-wasi-cost.mjs"), artifact,
  "--budget", path.join(webRoot, "benchmarks/tex-engine-cost-budget.json"),
  "--output", path.join(outputDir, "tex-engine-cost.json"),
  "--compile-samples", "0"
]);
const wasm = await readFile(artifact);
const name = `tex-engine-${createHash("sha256").update(wasm).digest("hex")}.gzip.bin`;
await writeFile(path.join(outputDir, name), gzipSync(wasm, { level: 9 }));
await writeFile(path.join(outputDir, "index.json"), JSON.stringify({ wasm: name }));
