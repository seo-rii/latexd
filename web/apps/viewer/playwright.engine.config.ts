import { defineConfig } from "@playwright/test";

import wasm from "./playwright.wasm.config.ts";

// The experimental TeX engine in the browser. See test/tex-engine.spec.ts for what it
// needs. LATEXD_CHROMIUM names a browser to use in place of the pinned one.
const executablePath = process.env.LATEXD_CHROMIUM;

export default defineConfig(wasm, {
  testMatch: "tex-engine.spec.ts",
  timeout: 120_000,
  use: executablePath ? { launchOptions: { executablePath } } : {}
});
