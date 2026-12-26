import { spawnSync } from "node:child_process";

const wasi = process.argv.includes("--wasi");
const env = {
  ...process.env,
  LATEXD_VIEWER_BASE_PATH: wasi ? "/latexd" : "/viewer",
  VITE_LATEXD_BROWSER_ONLY: String(wasi)
};

// Reuse the package manager running this script. Node cannot directly spawn
// pnpm.cmd on Windows, and inline shell environment assignments are not portable.
const cli = process.env.npm_execpath;
const playwright = ["exec", "playwright", "test"];
if (wasi) playwright.push("--config", "playwright.wasm.config.ts");
for (const args of [["run", "build"], playwright]) {
  const result = spawnSync(cli ? process.execPath : "pnpm", cli ? [cli, ...args] : args, {
    env,
    stdio: "inherit"
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}
