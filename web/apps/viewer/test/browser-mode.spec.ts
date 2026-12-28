import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { expect, test } from "@playwright/test";
import { arxivBasic, measureArxivBasicEdits, measureVisibleEdits } from "./visible-edits";
import { comparePreviewPdf } from "./preview-pdf";
import { expectDownloadedPanels, expectPreviewPanels, panelPdf } from "./pdf-panels";

const testDirectory = path.dirname(fileURLToPath(import.meta.url));

test.beforeEach(async ({ context }) => {
  const wafCookie = process.env.LATEXD_TEST_WAF_COOKIE;
  if (wafCookie) {
    await context.addCookies([{
      name: "dev_bypass_waf",
      value: wafCookie,
      url: "http://127.0.0.1:4390"
    }]);
  }
});

test("static viewer renders display-list pages and retains PDF comparison output", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  const downloads: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.includes("/wasi/latexd-wasi")) downloads.push(path);
  });

  await page.goto("./", { waitUntil: "domcontentloaded" });
  await expect(page.getByText("local WASM compiler")).toBeVisible({ timeout: 15_000 });
  const browserPreview = page.locator('[aria-label="WebAssembly document preview"]');
  const pdfPreview = page.getByTitle("Compiled PDF preview");
  try {
    await expect(browserPreview).toHaveAttribute("data-build-revision", "1");
  } finally {
    // Keep the same readiness deadline. Capture network vs compiler timing
    // even on a timeout, without recording project text or full URLs.
    const timing = await page.evaluate(() => ({
      nowMs: performance.now(),
      entries: performance.getEntries().filter((entry) =>
        entry.name.startsWith("latexd:wasi-") || entry.name.includes("/wasi/latexd-wasi")
      ).map((entry) => ({
        name: entry.name.split("/").at(-1),
        startMs: entry.startTime, durationMs: entry.duration,
        bytes: (entry as PerformanceResourceTiming).decodedBodySize,
        initiator: (entry as PerformanceResourceTiming).initiatorType
      }))
    }));
    const path = testInfo.outputPath("wasi-startup.json");
    await writeFile(path, JSON.stringify({ downloads, ...timing }, null, 2));
    await testInfo.attach("wasi-startup", { path, contentType: "application/json" });
  }
  expect(downloads).toHaveLength(1);
  expect(downloads[0]).toMatch(/\/wasi\/latexd-wasi-[0-9a-f]{64}\.gzip\.bin$/);
  await expect(page.locator('head link[rel="preload"][as="fetch"]')).toHaveAttribute("href", downloads[0]);
  await expect(browserPreview).toHaveAttribute("data-compile-mode", "one_shot");
  await expect(browserPreview).toHaveAttribute("data-page-ids", /^[0-9a-f]{64}$/);
  await expect(browserPreview).toHaveAttribute("data-page-hashes", /^[0-9a-f]{64}$/);
  await expect(browserPreview).toHaveAttribute("data-page-sizes", /^\d+(?:\.\d+)?x\d+(?:\.\d+)?$/);
  const displayPage = page.locator(".display-list-page");
  await expect(displayPage).toHaveCount(1);
  await expect(displayPage).toHaveAttribute("data-page-id", /^[0-9a-f]{64}$/);
  await expect(displayPage.locator("svg")).toHaveAttribute("viewBox", /^0 0 \d+(?:\.\d+)? \d+(?:\.\d+)?$/);
  const heading = displayPage.getByText("Try it", { exact: true });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const outlinedTitle = displayPage.getByRole("img", {
    name: "latexd in WebAssembly",
    exact: true
  });
  await expect(outlinedTitle).toBeVisible();
  await expect(outlinedTitle).toHaveAttribute("data-text-rendering", "positioned-outline");
  await heading.hover();
  await expect(page.locator("[data-browser-source-hover]")).toContainText("main.tex:");
  await heading.click();
  await expect(editor).toBeFocused();
  await expect.poll(() => editor.evaluate((input) => {
    const textarea = input as HTMLTextAreaElement;
    return textarea.value.slice(textarea.selectionStart, textarea.selectionEnd);
  })).toBe("Try it");
  await expect(displayPage.locator("svg")).toContainText("x^2");
  const fontBackedRun = displayPage.locator('[data-resolved-font-face="cmr10"]').first();
  await expect(fontBackedRun).toBeVisible();
  await expect(fontBackedRun).toHaveAttribute("data-font-content-hash", /^blake3:[0-9a-f]{64}$/);
  await expect(fontBackedRun).toHaveAttribute("data-positioned-glyph-count", /^[1-9]\d*$/);
  await expect(fontBackedRun).toHaveAttribute("data-text-rendering", "positioned-outline");
  await expect(fontBackedRun.locator("path")).not.toHaveCount(0);
  const cssFallbackCount = await displayPage.locator('[data-text-rendering="css-fallback"]').count();
  expect(cssFallbackCount).toBeGreaterThan(0);
  await expect(browserPreview).toContainText(`${cssFallbackCount} CSS text fallback(s)`);
  const initialPageWidth = (await displayPage.boundingBox())?.width ?? 0;
  const zoomIn = page.getByRole("button", { name: "Zoom in" });
  await zoomIn.click();
  await expect(browserPreview).toHaveAttribute("data-zoom-percent", "110");
  await expect.poll(async () => (await displayPage.boundingBox())?.width ?? 0)
    .toBeGreaterThan(initialPageWidth * 1.05);
  for (let step = 0; step < 9; step += 1) {
    await zoomIn.click();
  }
  await expect(browserPreview).toHaveAttribute("data-zoom-percent", "200");
  const zoomedPageBox = await displayPage.boundingBox();
  const previewBox = await browserPreview.boundingBox();
  expect(zoomedPageBox).not.toBeNull();
  expect(previewBox).not.toBeNull();
  expect(zoomedPageBox!.x).toBeGreaterThanOrEqual(previewBox!.x - 1);
  await expect.poll(() => browserPreview.evaluate((container) => (
    container.scrollWidth > container.clientWidth
  ))).toBe(true);
  await page.getByRole("button", { name: "Reset zoom" }).click();
  await expect(browserPreview).toHaveAttribute("data-zoom-percent", "100");
  await expect(pdfPreview).toHaveCount(0);
  await expect(page.locator(".browser-page")).toHaveCount(0);
  const pdfLink = page.getByRole("link", { name: "Download PDF" });
  await expect(pdfLink).toBeVisible();
  const initialPdfUrl = await pdfLink.getAttribute("href");
  const initialPageIds = await browserPreview.getAttribute("data-page-ids");
  expect(initialPdfUrl).toBeTruthy();
  expect(initialPageIds).toBeTruthy();
  await page.getByRole("button", { name: "PDF output" }).click();
  await expect(pdfPreview).toBeVisible();
  await expect(pdfPreview).toHaveAttribute("src", initialPdfUrl!);
  const pdfText = await pdfPreview.evaluate(async (frame) => {
    const response = await fetch((frame as HTMLIFrameElement).src);
    return new TextDecoder().decode(await response.arrayBuffer());
  });
  expect(pdfText.slice(0, 8)).toContain("%PDF-");
  expect(pdfText).toContain("/BaseFont /CMR10");
  expect(pdfText).toContain("/FontFile");
  await page.getByRole("button", { name: "Fast preview" }).click();
  await expect(displayPage).toBeVisible();
  await expect(pdfPreview).toHaveCount(0);

  const trace = await measureVisibleEdits(page, "wasi", "Try it", "Edited in browser", 1);
  const expectedRevision = String(trace.samples.length + 1);

  await expect(page.locator(".editor-status p")).toContainText("Compiled locally");
  await expect(page.locator(".studio-hero__chips")).toContainText("last build ok");
  const editedHeading = displayPage.getByText("Edited in browser", { exact: true });
  await expect(editedHeading).toBeVisible();
  await editedHeading.click();
  await expect.poll(() => editor.evaluate((node) => {
    const input = node as HTMLTextAreaElement;
    return input.value.slice(input.selectionStart, input.selectionEnd);
  })).toBe("Edited in browser");
  await expect(browserPreview).toHaveAttribute("data-build-revision", expectedRevision);
  await expect.poll(() => browserPreview.getAttribute("data-page-ids")).not.toBe(initialPageIds);
  expect(trace.samples[0].revision).toBe(2);
  const updatedPageIds = await browserPreview.getAttribute("data-page-ids");
  const updatedPdfUrl = await pdfLink.getAttribute("href");
  expect(updatedPageIds).toBeTruthy();
  expect(updatedPdfUrl).toBeTruthy();
  expect(updatedPdfUrl).not.toBe(initialPdfUrl);
  await expect(pdfLink).toHaveAttribute("href", updatedPdfUrl!);
  await page.getByRole("button", { name: "PDF output" }).click();
  await expect(pdfPreview).toHaveAttribute("src", updatedPdfUrl!);

  const validSource = await editor.inputValue();
  await editor.fill("\\errmessage{expected browser compile failure}");

  await expect(page.locator(".editor-status__badge")).toHaveText("error", { timeout: 15_000 });
  const afterFailure = await page.evaluate(() => window.latexdPreviewLatency!());
  expect(afterFailure.samples).toEqual(trace.samples);
  expect(afterFailure.excluded.failed).toBe(1);
  await expect(browserPreview).toHaveAttribute("data-build-revision", expectedRevision);
  await expect(browserPreview).toHaveAttribute("data-page-ids", updatedPageIds!);
  await expect(pdfPreview).toHaveAttribute("src", updatedPdfUrl!);
  await expect(pdfLink).toHaveAttribute("href", updatedPdfUrl!);
  await editor.fill(validSource.replace("Edited in browser", "Recovered in browser"));
  await expect(browserPreview).toHaveAttribute("data-build-revision", String(Number(expectedRevision) + 2));
  await expect(pdfLink).not.toHaveAttribute("href", updatedPdfUrl!);
  expect(downloads).toHaveLength(1);
  expect(await page.evaluate(() => performance.getEntriesByName("latexd:wasi-module").length)).toBe(1);
  expect(pageErrors).toEqual([]);
});

test("WASI paints the same multi-page edits as the daemon workload", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(fileURLToPath(arxivBasic));
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  const pages = preview.locator(".display-list-page");
  await expect(pages.nth(1)).toBeAttached();
  const trace = await measureArxivBasicEdits(page, "wasi", 2);
  await expect(preview).toHaveAttribute("data-build-revision", String(2 + trace.samples.length));
  await expect(pages.nth(1)).toBeAttached();
});

test("WASI accepts article equation numbering and still rejects unknown renewals", async ({ page }) => {
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const source = String.raw`\documentclass[12pt]{article}
\usepackage[centertags]{amsmath}
\numberwithin{equation}{section}
\renewcommand{\theequation}{\thesection.\arabic{equation}}
\begin{document}
\section{Orchard}
\begin{equation}x = 1\end{equation}
\end{document}`;
  await editor.fill(source);
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  await expect(preview).toContainText("Orchard");
  const pdf = page.getByRole("link", { name: "Download PDF" });
  const published = await pdf.getAttribute("href");
  expect(published).toMatch(/^blob:/);

  await editor.fill(source.replace("\\theequation", "\\missingcounterformat"));
  await expect(page.locator(".editor-status p")).toContainText(
    "renewcommand \\missingcounterformat undefined", { timeout: 15_000 }
  );
  await expect(preview).toHaveAttribute("data-build-revision", "2");
  await expect(pdf).toHaveAttribute("href", published!);
});

test("references, page references and citations resolve in the browser", async ({ page }) => {
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.getByPlaceholder("Type LaTeX here…").fill(String.raw`\documentclass{article}
\begin{document}
See \ref{sec:end} on page \pageref{sec:end}, \cite{second} and \ref{lost}.
\section{Start}
\newpage
\section{End}\label{sec:end}
\begin{thebibliography}{9}
\bibitem{first} First entry.
\bibitem{second} Second entry.
\end{thebibliography}
\end{document}`);
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  await expect(preview).toContainText(/See\s*2\s*on\s*page\s*2,\s*\[2\]\s*and\s*\[\?\]\./);
  await expect(preview.locator(".browser-diagnostics")).toContainText(
    "main.tex: undefined reference `lost`"
  );
});

test("in-place edits refresh page content while preserving DOM identity and scroll", async ({ page }) => {
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));

  await page.goto("./", { waitUntil: "domcontentloaded" });
  const browserPreview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(browserPreview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const source = String.raw`\documentclass{article}
\begin{document}
Page one stable.
\newpage
Page two before.
\newpage
Page three stable.
\end{document}`;
  await editor.fill(source);
  await expect(page.locator(".editor-status p")).toContainText("Compiled locally", {
    timeout: 15_000
  });

  const pages = page.locator(".display-list-page");
  await expect(pages).toHaveCount(3);
  const thirdLink = pages.nth(2).getByRole("link", { name: "Select source for Page", exact: true });
  const thirdRun = thirdLink.locator("[data-source-key]");
  const originalSpan = (await thirdRun.getAttribute("data-source-key"))!.split(":").slice(1).map(Number);
  const originalIds = await pages.evaluateAll((nodes) => nodes.map((node, index) => {
    (node as HTMLElement).dataset.domInstance = `original-${index}`;
    return (node as HTMLElement).dataset.pageId ?? "";
  }));
  const originalAnchorOffset = await browserPreview.evaluate((container) => {
    const pages = container.querySelectorAll<HTMLElement>(".display-list-page");
    const anchor = pages[2];
    container.scrollTop = Math.max(0, anchor.offsetTop - 48);
    return anchor.getBoundingClientRect().top - container.getBoundingClientRect().top;
  });
  await expect.poll(() => browserPreview.evaluate((container) => container.scrollTop))
    .toBeGreaterThan(0);

  const edited = source.replace("Page two before.", "Page two edited here.");
  await editor.fill(edited);
  await expect(page.locator(".editor-status p")).toContainText("Compiled locally", {
    timeout: 15_000
  });
  await expect(pages).toHaveCount(3);
  const updatedIds = await pages.evaluateAll((nodes) => nodes.map((node) => (
    (node as HTMLElement).dataset.pageId ?? ""
  )));
  expect(updatedIds[0]).toBe(originalIds[0]);
  expect(updatedIds[1]).not.toBe(originalIds[1]);
  expect(updatedIds[2]).toBe(originalIds[2]);
  await expect(pages.nth(0)).toHaveAttribute("data-dom-instance", "original-0");
  await expect(pages.nth(1)).toHaveAttribute("data-dom-instance", "original-1");
  await expect(pages.nth(1)).toContainText("edited");
  await expect(pages.nth(1)).not.toContainText("before");
  await expect(pages.nth(2)).toHaveAttribute("data-dom-instance", "original-2");
  const updatedAnchorOffset = await browserPreview.evaluate((container) => {
    const anchor = container.querySelectorAll<HTMLElement>(".display-list-page")[2];
    return anchor.getBoundingClientRect().top - container.getBoundingClientRect().top;
  });
  expect(Math.abs(updatedAnchorOffset - originalAnchorOffset)).toBeLessThan(2);
  // Its paint ID stayed the same, but the longer preceding page shifted
  // every byte offset. The source link must follow the incoming revision.
  const shifted = originalSpan.map((offset) => offset + edited.length - source.length);
  await expect(thirdRun).toHaveAttribute("data-source-key", `main.tex:${shifted.join(":")}`);
  // The center falls between painted glyphs in this text run.
  await thirdRun.click({ timeout: 5_000 });
  await expect.poll(() => editor.evaluate((node) => {
    const input = node as HTMLTextAreaElement;
    return [input.selectionStart, input.selectionEnd];
  })).toEqual(shifted);
  expect(pageErrors).toEqual([]);
});

test("long previews keep SVG destinations and source links across viewport changes", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const sections = Array.from({ length: 36 }, (_, index) => "WindowPage" + index);
  sections[0] = "Firstpage";
  sections[17] = "\\label{midpoint}Middlepage";
  sections[35] = "Bottompage\\par\\href{midpoint}{Jump}";
  await editor.fill("\\documentclass{article}\n\\usepackage{hyperref}\n\\begin{document}\n"
    + sections.join("\n\\newpage\n") + "\n\\end{document}");
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  const pages = preview.locator(".display-list-page");
  const first = pages.first();
  const middle = pages.nth(17);
  const last = pages.last();
  await expect(pages.locator("svg[viewBox]")).toHaveCount(36);
  await expect(first).toHaveAttribute("data-page-rendered", "true");
  await expect(first.locator("path").first()).toBeAttached();
  await expect(middle).toHaveAttribute("data-page-rendered", "false");
  await expect(middle.locator("#destination-midpoint")).toBeAttached();
  await expect(last.locator("path, text")).toHaveCount(0);

  const focused = first.getByRole("link", { name: "Select source for Firstpage", exact: true });
  await focused.focus();
  await last.evaluate((node) => node.scrollIntoView({ block: "center" }));
  await expect(last).toHaveAttribute("data-page-rendered", "true");
  await expect(last).toContainText("Bottompage");
  await expect(focused).toBeFocused();
  await editor.focus();
  await expect(first).toHaveAttribute("data-page-rendered", "false");
  await expect(first.locator("path, text")).toHaveCount(0);

  const link = last.getByRole("link", { name: "Open midpoint" });
  await expect(link).toHaveAttribute("href", "#destination-midpoint");
  await link.click();
  await expect(middle).toBeFocused();
  await expect(middle).toBeInViewport();
  await expect(middle).toHaveAttribute("data-page-rendered", "true");
  const source = middle.getByRole("link", { name: "Select source for Middlepage", exact: true });
  await source.click();
  await expect(editor).toBeFocused();
  await expect.poll(() => editor.evaluate((node) => {
    const input = node as HTMLTextAreaElement;
    return input.value.slice(input.selectionStart, input.selectionEnd);
  })).toBe("Middlepage");
  await expect(last).toHaveAttribute("data-page-rendered", "false");
});

test("source links respect Windows line endings in imported projects", async ({ page }, testInfo) => {
  const dir = testInfo.outputPath("crlf");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "main.tex"),
    "\\documentclass{article}\r\n% π\r\n\\begin{document}\r\nClicked word\r\n\\end{document}");
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(dir);
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  await preview.getByRole("link", { name: "Select source for Clicked", exact: true }).click();
  const editor = page.getByPlaceholder("Type LaTeX here…");
  await expect(editor).toBeFocused();
  await expect.poll(() => editor.evaluate((node) => {
    const input = node as HTMLTextAreaElement;
    return input.value.slice(input.selectionStart, input.selectionEnd);
  })).toBe("Clicked");
  await page.keyboard.insertText("Replaced");
  await expect(preview).toHaveAttribute("data-build-revision", "3");
  await expect(preview).toContainText("Replaced word");
});

test("mixed-encoding project retains both entry and included text", async ({ page }, testInfo) => {
  const dir = testInfo.outputPath("mixed-encoding");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "Report.TEX"), Buffer.from(
    "\\documentclass{article}\n\\begin{document}R\xe9sum\xe9\\par\\input{chapter}\\end{document}",
    "latin1"
  ));
  await writeFile(path.join(dir, "chapter.tex"), Buffer.concat([
    Buffer.from("\ufeffCaf"), Buffer.from([0xe9]), Buffer.from(" π "), Buffer.from([0x92]), Buffer.from(" fin")
  ]));
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(dir);
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  await expect(editor).toHaveValue(/Résumé/);
  await expect(preview).toContainText("Résumé");
  await expect(preview).toContainText("Café π ’ fin");
  const warnings = preview.locator(".browser-diagnostics");
  await expect(warnings).toContainText("Report.TEX: interpreted 2 invalid UTF-8 byte(s) as Windows-1252");
  await expect(warnings).toContainText("chapter.tex: interpreted 2 invalid UTF-8 byte(s) as Windows-1252");
  await page.getByRole("combobox", { name: "LaTeX file" }).selectOption("chapter.tex");
  await expect(editor).toHaveValue("Café π ’ fin");
  await editor.fill("Café π ’ revised");
  await expect(preview).toHaveAttribute("data-build-revision", "3");
  await expect(preview).toContainText("Café π ’ revised");
  await expect(warnings).toContainText("Report.TEX");
  await expect(warnings).not.toContainText("chapter.tex");
});

test("editing a child preserves the entry document and allows an explicit change", async ({ page }, testInfo) => {
  const dir = testInfo.outputPath("project");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "chapter.tex"), "Initial");
  await writeFile(path.join(dir, "report.tex"),
    "\\documentclass{article}\n\\begin{document}Parent\\par\\input{chapter}\\end{document}");
  await writeFile(path.join(dir, "second.tex"),
    "\\documentclass{article}\n\\begin{document}Alternate\\par\\input{chapter}\\end{document}");
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(dir);
  const entry = page.getByRole("combobox", { name: "Compile from" });
  const file = page.getByRole("combobox", { name: "LaTeX file" });
  await expect(entry).toHaveValue("report.tex");
  await expect(preview).toContainText("Initial");
  await file.selectOption("chapter.tex");
  const editor = page.getByPlaceholder("Type LaTeX here…");
  await editor.fill("Revised");
  await expect(preview).toContainText("Revised");
  await expect(preview).toContainText("Parent");
  await entry.selectOption("second.tex");
  await expect(preview).toContainText("Alternate");
  await expect(preview).toContainText("Revised");
  await expect(file).toHaveValue("chapter.tex");
  await expect(editor).toHaveValue("Revised");
});

test("browser project images survive failed builds and release replaced URLs", async ({ page }) => {
  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));

  await page.goto("./", { waitUntil: "domcontentloaded" });
  const browserPreview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(browserPreview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });

  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(
    path.join(testDirectory, "fixtures/browser-image-project")
  );

  await expect(page.locator(".editor-status p")).toContainText("Compiled locally", {
    timeout: 15_000
  });
  const image = page.locator(".display-list-page image");
  await expect(image).toHaveCount(1);
  const imageUrl = await image.getAttribute("href");
  expect(imageUrl).toMatch(/^blob:/);
  await expect.poll(() => page.evaluate(async (url) => {
    try {
      return (await fetch(url)).ok;
    } catch {
      return false;
    }
  }, imageUrl!)).toBe(true);

  const editor = page.getByPlaceholder("Type LaTeX here…");
  await editor.fill("\\errmessage{expected asset build failure}");
  await expect(page.locator(".editor-status__badge")).toHaveText("error", { timeout: 15_000 });
  await expect(image).toHaveAttribute("href", imageUrl!);
  await expect.poll(() => page.evaluate(async (url) => {
    try {
      return (await fetch(url)).ok;
    } catch {
      return false;
    }
  }, imageUrl!)).toBe(true);

  await editor.fill(String.raw`\documentclass{article}
\begin{document}
Image removed.
\end{document}`);
  await expect(page.locator(".editor-status p")).toContainText("Compiled locally", {
    timeout: 15_000
  });
  await expect(image).toHaveCount(0);
  await expect.poll(() => page.evaluate(async (url) => {
    try {
      return (await fetch(url)).ok;
    } catch {
      return false;
    }
  }, imageUrl!)).toBe(false);
  expect(pageErrors).toEqual([]);
});

test("WASI loads PDFium on demand and paints selected PDF pages in source order", async ({
  page, context, baseURL
}, testInfo) => {
  test.setTimeout(60_000);
  const origin = new URL(baseURL!).origin;
  const unexpected: string[] = [];
  const decoders: string[] = [];
  let projectOpen = false;
  await context.route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.protocol === "http:" || url.protocol === "https:") {
      if (url.origin !== origin || request.method() !== "GET") {
        // Block from navigation onwards, measure requests attributable to
        // the imported project after the starter document is ready.
        if (projectOpen) unexpected.push(request.method() + " " + url.origin);
        return route.abort();
      }
      if (/pdfium.*\.wasm$/i.test(url.pathname)) decoders.push(url.pathname);
    }
    return route.continue();
  });

  const picker = page.locator('input[type="file"][webkitdirectory]');
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  const pdf = page.getByRole("link", { name: "Download PDF" });
  const revision = (n: number) => expect(preview).toHaveAttribute(
    "data-build-revision", String(n), { timeout: 15_000 }
  );
  async function openProject(name: string, tex: string, panels: Buffer) {
    const dir = testInfo.outputPath(name);
    await mkdir(dir, { recursive: true });
    await writeFile(path.join(dir, "main.tex"), tex);
    await writeFile(path.join(dir, "panels.pdf"), panels);
    await picker.setInputFiles(dir);
  }

  await page.setViewportSize({ width: 1920, height: 1440 });
  await page.goto("./", { waitUntil: "domcontentloaded" });
  await revision(1);
  projectOpen = true;
  const input = panelPdf();
  const source = String.raw`\documentclass{article}
\usepackage{pdfpages}
\begin{document}
\includepdf[pages={3,1,3}]{panels.pdf}
\end{document}`;
  // Merely importing a folder with a PDF must not download a second WASM.
  await openProject("ordinary", String.raw`\documentclass{article}
\begin{document}No images.\end{document}`, input);
  await revision(2);
  expect(decoders).toEqual([]);

  await openProject("selected", source, input);
  await revision(3);
  expect(decoders).toHaveLength(1);
  const selected = ["blue", "red", "blue"];
  await expectPreviewPanels(page, selected);
  await expectDownloadedPanels(page, testInfo.outputPath("selected.pdf"), selected);

  const edited = source.replace("3,1,3", "2,3,1");
  await page.getByPlaceholder("Type LaTeX here…").fill(edited);
  await revision(4);
  const reordered = ["green", "blue", "red"];
  await expectPreviewPanels(page, reordered);
  const lastGood = await pdf.getAttribute("href");
  expect(lastGood).toMatch(/^blob:/);

  // The same path with different bytes must not hit the previous PDF cache.
  await openProject("broken", edited, Buffer.from("%PDF-1.4\ntruncated\n"));
  await expect(page.locator(".editor-status__badge")).toHaveText("error", { timeout: 15_000 });
  await expect(page.locator(".editor-status p")).toContainText(/pdf/i);
  await revision(4);
  await expect(pdf).toHaveAttribute("href", lastGood!);
  await expectPreviewPanels(page, reordered);
  expect(decoders).toHaveLength(1);
  expect(unexpected).toEqual([]);
});

test("browser SVG and downloaded PDF agree on math, table, image and link pages", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1440 });
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(
    path.join(testDirectory, "fixtures/browser-image-project")
  );
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  await page.getByPlaceholder("Type LaTeX here…").fill(String.raw`\documentclass{article}
\usepackage{graphicx}
\usepackage{hyperref}
\begin{document}
\[ x^2 + y^2 = z^2 \]
\newpage
\begin{tabular}{|l|r|}
\hline
Item & Value \\
\hline
Alpha & 12 \\
Beta & 345 \\
\hline
\end{tabular}
\newpage
\includegraphics[width=72pt]{figure.svg}
\newpage
\href{https://example.com/reference}{Visible reference}
\end{document}`);
  await expect(preview).toHaveAttribute("data-build-revision", "3", { timeout: 15_000 });
  const pages = preview.locator(".display-list-page");
  await expect(pages).toHaveCount(4);
  const { metrics, links } = await comparePreviewPdf(page);
  expect(links).toMatch(/^\s*4\s+Annotation\s+https:\/\/example\.com\/reference\s*$/m);
  for (const [index, score] of metrics.entries()) {
    const detail = `Page ${index + 1}: ${JSON.stringify(score)}`;
    const minInk = [50, 400, 2000, 100][index];
    expect(Math.min(score.svgInk, score.pdfInk), detail).toBeGreaterThan(minInk);
    expect(Math.min(score.svgCoverage, score.pdfCoverage), detail).toBeGreaterThan(0.8);
    for (let axis = 0; axis < 2; axis++) {
      expect(Math.abs(score.svgSize[axis] - score.pdfSize[axis]), detail).toBeLessThanOrEqual(1);
    }
  }
  // The light circle must remain above the orange rounded rectangle.
  // Location alone misses occlusion when the two colors share a footprint.
  const figure = metrics[2];
  expect(Math.min(figure.svgOrange, figure.pdfOrange)).toBeGreaterThan(2000);
  expect(Math.min(figure.svgCream, figure.pdfCream)).toBeGreaterThan(300);
  await expect(pages.nth(0)).toContainText("x2+y2=z2");
  const x = await pages.nth(0).getByRole("img", { name: "x", exact: true }).boundingBox();
  const power = await pages.nth(0).getByRole("img", { name: "2", exact: true }).first().boundingBox();
  expect(power!.y).toBeLessThan(x!.y);
  expect(power!.x).toBeGreaterThan(x!.x);
  await expect(pages.nth(1)).toContainText("Alpha");
  await expect(pages.nth(1).locator("svg > rect").first()).toBeAttached();
  await expect(pages.nth(2).locator("image")).toHaveCount(1);
  await expect(pages.nth(3).locator('a[href="https://example.com/reference"]')).toHaveCount(1);
});

test("browser SVG and downloaded PDF agree on rotated and cropped images", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1920, height: 1440 });
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  // The mark is different under every rotation, reflection and crop used here.
  const marks = [[0, 0, 120, 8], [0, 0, 16, 80], [40, 24, 32, 20], [96, 56, 16, 16]];
  const png = await page.evaluate((marks) => {
    const canvas = document.createElement("canvas");
    canvas.width = 120;
    canvas.height = 80;
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "white";
    ctx.fillRect(0, 0, 120, 80);
    ctx.fillStyle = "black";
    for (const [x, y, width, height] of marks) ctx.fillRect(x, y, width, height);
    return canvas.toDataURL("image/png").split(",")[1];
  }, marks);
  const dir = testInfo.outputPath("marks");
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, "mark.png"), Buffer.from(png, "base64"));
  await writeFile(path.join(dir, "mark.svg"),
    '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80">' +
    marks.map(([x, y, w, h]) => `<rect x="${x}" y="${y}" width="${w}" height="${h}"/>`).join("") +
    "</svg>");
  const images = [
    "[width=120pt,angle=90,origin=c]{mark.png}",
    "[width=120pt,angle=-30]{mark.svg}",
    "[width=160pt,trim=0 24 40 0,clip]{mark.png}",
    "[width=160pt,viewport=8 40 80 80,clip]{mark.svg}",
    "[width=120pt,viewport=30 20 120 80]{mark.png}",
    "[width=160pt,trim=0 24 40 0,clip,angle=90,origin=c]{mark.svg}"
  ];
  await writeFile(path.join(dir, "main.tex"), String.raw`\documentclass{article}
\usepackage{graphicx}
\begin{document}
` + images.map((image) => String.raw`\includegraphics` + image).join("\n\\newpage\n") + String.raw`
\end{document}`);
  await page.locator('input[type="file"][webkitdirectory]').setInputFiles(dir);
  await expect(preview).toHaveAttribute("data-build-revision", "2", { timeout: 15_000 });
  await expect(preview.locator(".display-list-page image")).toHaveCount(images.length);
  const { metrics } = await comparePreviewPdf(page);
  expect(metrics).toHaveLength(images.length);
  for (const [index, score] of metrics.entries()) {
    const detail = `${images[index]}: ${JSON.stringify(score)}`;
    expect.soft(Math.min(score.svgInk, score.pdfInk), detail).toBeGreaterThan(1000);
    expect.soft(Math.min(score.svgCoverage, score.pdfCoverage), detail).toBeGreaterThan(0.95);
  }
});

test("a busy compiler worker leaves controls responsive and is terminated on a new edit", async ({ page }) => {
  // Deterministically hold a worker inside synchronous execution. This uses the
  // production worker bundle for normal requests before and after cancellation.
  await page.route("**/browser-compiler.worker-*.js", async (route) => {
    const response = await route.fetch();
    await route.fulfill({
      response,
      body: `${await response.text()}
        const compile = globalThis.onmessage;
        globalThis.onmessage = (event) => {
          if (event.data.type !== "compile") return compile(event);
          const source = new TextDecoder().decode(event.data.files["main.tex"]);
          if (source.includes("TEST_BLOCK_WORKER")) {
            postMessage({ type: "test_busy" });
            while (true) {}
          }
          return compile(event);
        };
      `
    });
  });
  await page.addInitScript(() => {
    const state = { busy: false, created: 0, terminated: 0 };
    (window as unknown as { compilerTest: typeof state }).compilerTest = state;
    const NativeWorker = window.Worker;
    window.Worker = class extends NativeWorker {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        state.created += 1;
        this.addEventListener("message", ({ data }) => {
          if (data.type === "test_busy") state.busy = true;
        });
      }
      terminate() {
        state.terminated += 1;
        super.terminate();
      }
    };
  });

  const pageErrors: string[] = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  const pdfLink = page.getByRole("link", { name: "Download PDF" });
  const initialPdf = await pdfLink.getAttribute("href");
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const source = await editor.inputValue();
  await editor.fill(`${source}\n% TEST_BLOCK_WORKER`);
  await expect.poll(() => page.evaluate(() => (
    window as unknown as { compilerTest: { busy: boolean } }
  ).compilerTest.busy)).toBe(true);

  await page.getByRole("button", { name: "Zoom in" }).click({ timeout: 2_000 });
  await expect(preview).toHaveAttribute("data-zoom-percent", "110");
  await expect(pdfLink).toHaveAttribute("href", initialPdf!);
  await expect(preview).toHaveAttribute("data-build-revision", "1");

  await editor.fill(source.replace("Try it", "Recovered after cancellation"), { timeout: 2_000 });
  await expect(page.locator(".display-list-page").getByText("Recovered after cancellation", {
    exact: true
  })).toBeVisible({ timeout: 15_000 });
  await expect.poll(() => page.evaluate(() => (
    window as unknown as { compilerTest: { created: number; terminated: number } }
  ).compilerTest)).toMatchObject({ created: 2, terminated: 1 });
  await expect(pdfLink).not.toHaveAttribute("href", initialPdf!);
  expect(await page.evaluate(() => performance.getEntriesByName("latexd:wasi-module").length)).toBe(1);
  expect(pageErrors).toEqual([]);
});

test("a TeX error and typing during a short build keep the compiler worker", async ({ page }) => {
  // Hold one build briefly and fail it, so that a stale error would be visible.
  await page.route("**/browser-compiler.worker-*.js", async (route) => {
    const response = await route.fetch();
    await route.fulfill({
      response,
      body: `${await response.text()}
        const compile = globalThis.onmessage;
        globalThis.onmessage = (event) => {
          const { type, requestId, revision, files } = event.data;
          if (type !== "compile"
            || !new TextDecoder().decode(files["main.tex"]).includes("TEST_SHORT_BUILD")) {
            return compile(event);
          }
          postMessage({ type: "test_busy" });
          setTimeout(() => postMessage({
            type: "failed", requestId, revision, error: "Superseded error"
          }), 50);
        };
      `
    });
  });
  await page.addInitScript(() => {
    const state = { created: 0, terminated: 0, statuses: [] as string[] };
    (window as unknown as { compilerTest: typeof state }).compilerTest = state;
    const NativeWorker = window.Worker;
    window.Worker = class extends NativeWorker {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        state.created += 1;
        this.addEventListener("message", ({ data }) => {
          if (data.type !== "test_busy") return;
          const status = document.querySelector(".editor-status")!;
          new MutationObserver(() => state.statuses.push(status.textContent!))
            .observe(status, { subtree: true, childList: true, characterData: true });
          // Type here. A round trip to the test could outlast the build.
          const editor = document.querySelector("textarea")!;
          editor.value = editor.value.replace("TEST_SHORT_BUILD", "Typed during a build");
          editor.dispatchEvent(new InputEvent("input", { bubbles: true }));
        });
      }
      terminate() {
        state.terminated += 1;
        super.terminate();
      }
    };
  });

  await page.goto("./", { waitUntil: "domcontentloaded" });
  const preview = page.locator('[aria-label="WebAssembly document preview"]');
  await expect(preview).toHaveAttribute("data-build-revision", "1", { timeout: 15_000 });
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const source = await editor.inputValue();
  await editor.fill("\\errmessage{expected failure}");
  await expect(page.locator(".editor-status__badge")).toHaveText("error", { timeout: 15_000 });
  await editor.fill(source.replace("Try it", "TEST_SHORT_BUILD"));
  await expect(preview).toContainText("Typed during a build", { timeout: 15_000 });
  const state = await page.evaluate(() => (
    window as unknown as { compilerTest: { created: number; terminated: number; statuses: string[] } }
  ).compilerTest);
  expect(state).toMatchObject({ created: 1, terminated: 0 });
  expect(state.statuses.join("\n")).toContain("Compiled locally");
  expect(state.statuses.join("\n")).not.toContain("Superseded error");
});
