import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { defineConfig } from "@playwright/test";

const viewerRoot = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(viewerRoot, "../../..");
// A site with pdfTeX uses it, and one without uses the compiler of the daemon.
const hasTex = existsSync(path.join(viewerRoot, ".svelte-kit/output/client/tex/index.json"));

export default defineConfig({
  testDir: "./test",
  testMatch: hasTex ? "tex-mode.spec.ts" : "browser-mode.spec.ts",
  timeout: hasTex ? 120_000 : 30_000,
  // The Firefox of Playwright has no optimizing compiler for WebAssembly, so engines take four times as long.
  expect: { timeout: hasTex ? 20_000 : 5_000 },
  workers: 1,
  projects: (hasTex ? ["chromium", "firefox", "webkit"] as const : ["chromium"] as const).map((browserName) => ({
    name: browserName, use: { browserName }
  })),
  use: {
    baseURL: "http://127.0.0.1:4390/latexd/",
    headless: true,
    trace: "on-first-retry"
  },
  webServer: {
    command: "LATEXD_VIEWER_BASE_PATH=/latexd VITE_LATEXD_BROWSER_ONLY=true pnpm -C web --filter @latexd/viewer-app exec vite preview --host 127.0.0.1 --port 4390",
    cwd: repoRoot,
    url: "http://127.0.0.1:4390/latexd/",
    reuseExistingServer: !process.env.CI,
    timeout: 30_000
  }
});
