import { writeFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";

// Reuse the smoke test's visible selection and real editor/renderer paths.
// Each edit must reach the screen before the next one starts. Never retry
// excluded edits to fill the sample window.
export async function measureVisibleEdits(
  page: Page, mode: "daemon" | "wasi", from: string, to: string, initialRevision: number
) {
  const count = Number(process.env.LATEXD_LATENCY_EDITS ?? 1);
  if (!Number.isInteger(count) || count < 1 || count > 100) {
    throw new Error("LATEXD_LATENCY_EDITS must be an integer from 1 through 100");
  }
  test.setTimeout(test.info().timeout + (count - 1) * 15_000);
  const editor = page.getByPlaceholder("Type LaTeX here…");
  const start = (await editor.inputValue()).indexOf(from);
  expect(start).toBeGreaterThan(0);
  await editor.focus();
  let previous = from;
  let revision = initialRevision;
  for (let i = 1; i <= count; i++) {
    await editor.evaluate((node, [start, length]) => {
      (node as HTMLTextAreaElement).setSelectionRange(start, start + length);
    }, [start, previous.length]);
    const replacement = i === count ? to : `${to} ${String(i).padStart(3, "0")}`;
    await page.keyboard.insertText(replacement);
    previous = replacement;
    await page.waitForFunction(() => !window.latexdPreviewLatency!().pending, null, {
      timeout: 31_000
    });
    const trace = await page.evaluate(() => window.latexdPreviewLatency!());
    expect(trace.samples, JSON.stringify(trace.excluded)).toHaveLength(i);
    const sample = trace.samples[i - 1];
    expect(sample).toMatchObject({ mode, inputs: 1 });
    expect(sample.revision).toBeGreaterThan(revision);
    expect(sample.commitToVisibleMs).toBeGreaterThan(0);
    expect(sample.editToSubmitMs + sample.submitToCommitMs + sample.commitToVisibleMs)
      .toBeCloseTo(sample.editToVisibleMs, 4);
    revision = sample.revision;
  }
  const trace = await page.evaluate(() => window.latexdPreviewLatency!());
  expect(Object.values(trace.excluded).every((value) => value === 0)).toBe(true);
  const path = test.info().outputPath("edit-to-visible.json");
  await writeFile(path, JSON.stringify(trace, null, 2));
  await test.info().attach("edit-to-visible", { path, contentType: "application/json" });
  return trace;
}
