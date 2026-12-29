import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const engine = process.argv.includes("--engine");
const browserOnly = engine || process.argv.includes("--wasi");
const env = {
  ...process.env,
  LATEXD_VIEWER_BASE_PATH: browserOnly ? "/latexd" : "/viewer",
  VITE_LATEXD_BROWSER_ONLY: String(browserOnly)
};
const viewerRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function run(command, args) {
  const result = spawnSync(command, args, { env, stdio: "inherit" });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

// Reuse the package manager running this script. Node cannot directly spawn
// pnpm.cmd on Windows, and inline shell environment assignments are not portable.
const cli = process.env.npm_execpath;
const pnpm = (args) => cli ? run(process.execPath, [cli, ...args]) : run("pnpm", args);
const script = (name, ...args) =>
  run(process.execPath, [path.join(viewerRoot, "../../scripts", name), ...args]);

pnpm(["run", "build"]);
// Without a TeX installation the engine tests are skipped and say so.
if (engine && spawnSync("kpsewhich", ["article.cls"]).status === 0) {
  script("build-tex-engine.mjs");
  const bibliography = spawnSync("kpsewhich", ["biblatex.sty"]).status === 0
    ? ["--document", path.join(viewerRoot, "test/fixtures/biblatex/main.tex")] : [];
  const bitmap = ["cmtt10.mf", "mf.base"].every((file) => spawnSync("kpsewhich", [file]).status === 0)
    && spawnSync("mf", ["--version"]).status === 0 ? ["--metafont", "cmtt10.600"] : [];
  script("build-tex-files.mjs", "--only-documents",
    ...bibliography, ...bitmap,
    "--out", path.join(viewerRoot, "test-results-engine/texmf"));
}
const playwright = ["exec", "playwright", "test"];
if (engine) playwright.push("--config", "playwright.engine.config.ts");
else if (browserOnly) playwright.push("--config", "playwright.wasm.config.ts");
pnpm(playwright);
