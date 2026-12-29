// The experimental TeX engine in the browser, with real TeX files.
//
// `pnpm test:e2e:engine` builds the engine and a small set of TeX files. They are not
// part of the viewer build, so the requests for them are answered from their directories.
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { expect, test, type Page } from "@playwright/test";

const viewerRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const engineFiles = path.join(viewerRoot, "static/tex-engine");
const texFiles = path.join(viewerRoot, "test-results-engine/texmf");

const paragraph = (name: string) =>
  `Paragraph ${name} has a few words, and ${"some more words follow ".repeat(12)}until its end.`;

const article = `\\documentclass{article}
\\usepackage{amsmath,amssymb,amsthm}
\\usepackage{graphicx}
\\usepackage{booktabs}
\\usepackage{hyperref}
\\begin{document}
\\section{Formulas}\\label{sec:formulas}
${paragraph("one")}
\\begin{equation}\\label{eq:sum}
  \\sum_{k=1}^{n} \\frac{\\alpha_k^2}{\\sqrt{1+x^2}} = \\int_0^\\infty e^{-t} \\, dt
\\end{equation}
\\newpage
\\section{A table}
${paragraph("two")}
\\begin{table}[h]
\\centering
\\caption{Numbers}
\\begin{tabular}{lr}
\\toprule
Name & Value \\\\
\\midrule
Seven & 7 \\\\
\\bottomrule
\\end{tabular}
\\end{table}
\\newpage
\\section{The end}
${paragraph("three")} See Section~\\ref{sec:formulas} and~\\eqref{eq:sum}.
\\end{document}
`;

const editor = (page: Page) => page.getByPlaceholder("Type LaTeX here…");
const preview = (page: Page) => page.getByLabel("TeX engine document preview");
const pages = (page: Page) => page.locator("[data-page-id]");
const status = (page: Page) => page.locator(".editor-status");
const revision = async (page: Page) =>
  Number(await preview(page).getAttribute("data-build-revision") ?? 0);

async function openEngine(page: Page) {
  await page.goto("./?compiler=engine", { waitUntil: "domcontentloaded" });
  await expect(pages(page)).toHaveCount(1, { timeout: 60_000 });
}

async function replaceText(page: Page, text: string) {
  const before = await revision(page);
  await editor(page).fill(text);
  await expect.poll(() => revision(page), { timeout: 60_000 }).toBeGreaterThan(before);
  await expect(status(page)).toContainText("saved");
}

test("without the TeX files the viewer says how to make them", async ({ context, page }) => {
  await context.route(/\/latexd\/(tex-engine|texmf)\//, (route) => route.fulfill({ status: 404 }));
  await page.goto("./?compiler=engine", { waitUntil: "domcontentloaded" });
  await expect(status(page)).toContainText("Run `pnpm -C web build:tex-");
  await page.getByRole("combobox", { name: /^Compiler/ }).selectOption("wasi");
  await expect(page.getByLabel("WebAssembly document preview")).toHaveAttribute("data-build-revision", /./);
});

test.describe("with real TeX files", () => {
  test.skip(!existsSync(path.join(engineFiles, "index.json")),
    "The TeX engine was not built (pnpm -C web build:tex-engine)");
  test.skip(!existsSync(path.join(texFiles, "index.json")),
    "There are no TeX files: pnpm -C web test:e2e:engine builds them where TeX Live is installed");

  test.beforeEach(async ({ context, page }) => {
    for (const [name, directory] of [["tex-engine", engineFiles], ["texmf", texFiles]]) {
      await context.route(`**/latexd/${name}/**`, (route) => {
        const file = new URL(route.request().url()).pathname.split(`/latexd/${name}/`)[1];
        return route.fulfill({ path: path.join(directory, path.normalize(`/${file}`)) });
      });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
  });

  test("an edit replaces only the page that it changes", async ({ page }) => {
    await openEngine(page);
    await replaceText(page, article);
    await expect(pages(page)).toHaveCount(3);
    // Pages are drawn when they come near.
    await pages(page).nth(2).scrollIntoViewIfNeeded();
    await expect(page.locator('[data-page-rendered="true"]')).toHaveCount(3);
    await expect(preview(page)).toContainText("0 diagnostics");
    await expect(pages(page).nth(0)).toContainText("1 Formulas");
    await expect(pages(page).nth(1)).toContainText("Table 1: Numbers");
    await expect(pages(page).nth(1)).toContainText("Seven 7");
    await expect(pages(page).nth(2)).toContainText("See Section 1 and (1).");

    // Marks on the elements, and what is on the canvases.
    const drawn = () => pages(page).evaluateAll((elements) => elements.map((element, index) => {
      (element as HTMLElement & { mark?: number }).mark ??= index;
      const canvas = element.querySelector("canvas")!;
      const copy = new OffscreenCanvas(canvas.width, canvas.height).getContext("2d")!;
      copy.drawImage(canvas, 0, 0);
      const pixels = copy.getImageData(0, 0, canvas.width, canvas.height).data;
      let ink = 0;
      for (let at = 0; at < pixels.length; at += 4) if (pixels[at] < 128) ink += at % 65_521;
      return {
        id: (element as HTMLElement).dataset.pageId,
        mark: (element as HTMLElement & { mark?: number }).mark,
        ink
      };
    }));
    const before = await drawn();
    expect(before.every(({ ink }) => ink > 0)).toBe(true);

    await replaceText(page, article.replace("Paragraph two has", "Paragraph two now has"));
    await expect(status(page)).toContainText("3 page(s), 1 new");
    await expect(pages(page).nth(1)).toContainText("Paragraph two now has a few words");
    const after = await drawn();
    expect(after.map(({ mark }) => mark)).toEqual([0, 1, 2]);
    expect([after[0], after[2]]).toEqual([before[0], before[2]]);
    expect(after[1].id).not.toBe(before[1].id);
    expect(after[1].ink).not.toBe(before[1].ink);

    // A click on the text of a page selects its source.
    await pages(page).nth(1).scrollIntoViewIfNeeded();
    const box = (await pages(page).nth(1).boundingBox())!;
    const first = { x: box.width * 0.3, y: box.height * 0.187 };
    await pages(page).nth(1).locator("canvas").click({ position: first });
    await expect(status(page)).toContainText(/Selected main\.tex:\d+:\d+ from preview/);
    const line = await editor(page).evaluate((node) => {
      const { value, selectionStart } = node as HTMLTextAreaElement;
      return value.slice(value.lastIndexOf("\n", selectionStart - 1) + 1).split("\n")[0];
    });
    expect(line).toContain("Paragraph two now has");

    const downloading = page.waitForEvent("download");
    await page.getByRole("button", { name: "Download PDF" }).click();
    const pdf = await readFile(await (await downloading).path());
    expect(pdf.subarray(0, 5).toString()).toBe("%PDF-");
  });

  test("the browser generates a PK from a generic font on demand", async ({ page }) => {
    const index = JSON.parse(await readFile(path.join(texFiles, "index.json"), "utf8"));
    const gf = index.files.pk?.["cmtt10.600gf"]?.[1];
    test.skip(!gf, "requires METAFONT and cmtt10.mf");
    expect(index.files.pk["cmtt10.600pk"]).toBeUndefined();
    await openEngine(page);
    await replaceText(page, String.raw`\pdfobjcompresslevel=0 \pdfcompresslevel=0
\documentclass{article}
\pdfmapline{-cmtt10}
\begin{document}
\pagestyle{empty}
\font\bitmap=cmtt10 \bitmap AAAAA
\end{document}`);
    await expect(page.locator('[data-page-rendered="true"]')).toHaveCount(1);
    await expect(preview(page)).toContainText("0 diagnostics");
    // Page numbers are disabled, so the only ink comes from the bitmap.
    const hasInk = await pages(page).locator("canvas").evaluate((canvas: HTMLCanvasElement) => {
      const copy = new OffscreenCanvas(canvas.width, canvas.height).getContext("2d")!;
      copy.drawImage(canvas, 0, 0);
      const pixels = copy.getImageData(0, 0, canvas.width, canvas.height).data;
      return pixels.some((value, i) => i % 4 === 0 && value < 128 && pixels[i + 3] > 0);
    });
    expect(hasInk).toBe(true);
    const downloading = page.waitForEvent("download");
    await page.getByRole("button", { name: "Download PDF" }).click();
    const pdf = await readFile(await (await downloading).path(), "latin1");
    expect(pdf).toContain("/Subtype /Type3");
    expect(pdf).toMatch(/BI \/W [1-9]\d* \/H [1-9]\d* \/IM true/);
  });

  test("a project font updates after an edit with unchanged metrics", async ({ page }) => {
    const folder = path.join(viewerRoot, "test/fixtures/metafont");
    await openEngine(page);
    const before = await revision(page);
    await page.locator('input[type="file"][webkitdirectory]').setInputFiles(folder);
    await expect.poll(() => revision(page)).toBeGreaterThan(before);
    const inspect = async (width: number) => {
      await expect(preview(page)).toContainText("0 diagnostics");
      await expect(page.locator('[data-page-rendered="true"]')).toHaveCount(1);
      const downloading = page.waitForEvent("download");
      await page.getByRole("button", { name: "Download PDF" }).click();
      const pdf = await readFile(await (await downloading).path(), "latin1");
      expect(pdf).toContain("/Subtype /Type3");
      expect(pdf).toContain("BI /W " + width + " /H 64 /IM true");
      return pages(page).locator("canvas").evaluate((canvas: HTMLCanvasElement) => {
        const copy = new OffscreenCanvas(canvas.width, canvas.height).getContext("2d")!;
        copy.drawImage(canvas, 0, 0);
        const pixels = copy.getImageData(0, 0, canvas.width, canvas.height).data;
        let ink = 0;
        for (let i = 0; i < pixels.length; i += 4) {
          if (pixels[i] < 128 && pixels[i + 3] > 0) ink++;
        }
        return ink;
      });
    };
    const ink = await inspect(58);
    expect(ink).toBeGreaterThan(0);
    await page.getByRole("combobox", { name: "LaTeX file" }).selectOption("shape.mf");
    const source = await readFile(path.join(folder, "shape.mf"), "utf8");
    await replaceText(page, source.replaceAll("62", "32"));
    const edited = await inspect(28);
    expect(edited).toBeGreaterThan(0);
    expect(edited).toBeLessThan(ink);
  });

  test("a numeric bibliography follows edits in a second resource and drops unsupported entries", async ({ page }) => {
    const index = JSON.parse(await readFile(path.join(texFiles, "index.json"), "utf8"));
    test.skip(!index.files.tex?.["biblatex.sty"], "requires biblatex");
    await openEngine(page);
    await page.locator('input[type="file"][webkitdirectory]').setInputFiles(
      path.join(viewerRoot, "test/fixtures/biblatex")
    );
    const first = pages(page).first();
    await expect(first).toContainText("Citations [1, 2]", { timeout: 60_000 });
    await expect(first).toContainText("Ada Bell and Robin Lane");
    await expect(first).toContainText("Henry Lee. Fresh Rain.");
    await page.getByRole("combobox", { name: "LaTeX file" }).selectOption("books.bib");
    const bibliography = await editor(page).inputValue();
    await replaceText(page, bibliography.replace("Fresh Rain", "Storm Front"));
    await expect(first).toContainText("Storm Front");
    await expect(first).not.toContainText("Fresh Rain");
    await expect(first).toContainText("Ada Bell and Robin Lane");
    await replaceText(page, bibliography.replace("@book", "@misc"));
    await expect(preview(page)).toContainText("add main.bbl to the project");
    await expect(first).not.toContainText("Storm Front");
  });

  test("numeric refsections restart labels and resume the outer bibliography", async ({ page }) => {
    const index = JSON.parse(await readFile(path.join(texFiles, "index.json"), "utf8"));
    test.skip(!index.files.tex?.["biblatex.sty"], "requires biblatex");
    await openEngine(page);
    await page.locator('input[type="file"][webkitdirectory]').setInputFiles(
      path.join(viewerRoot, "test/fixtures/biblatex")
    );
    const first = pages(page).first();
    await expect(first).toContainText("Citations [1, 2]", { timeout: 60_000 });
    const source = await editor(page).inputValue();
    await replaceText(page, source.replace("Citations \\cite{smith,other}.", String.raw`Start \cite{smith}.
\begin{refsection}[books.bib]
Book \cite{other}.
\printbibliography
\end{refsection}
\begin{refsection}
Article \cite{smith}.
\printbibliography
\end{refsection}
End \cite{other}.`));
    await expect(first).toContainText("Start [1]");
    await expect(first).toContainText("Book [1]");
    await expect(first).toContainText("Article [1]");
    await expect(first).toContainText("End [2]");
    await expect(first).toContainText("[1] Henry Lee.");
    await expect(first).toContainText("[2] Henry Lee.");
  });

  test("deep nesting and endless macros do not stop the viewer", async ({ page }) => {
    await openEngine(page);
    const body = (text: string) => `\\documentclass{article}\\begin{document}${text}\\end{document}`;
    await editor(page).fill(body(`${"\\hbox{".repeat(9000)}x${"}".repeat(9000)}`));
    await expect(status(page)).toContainText("nested too deeply", { timeout: 60_000 });
    await expect(pages(page)).toHaveCount(1);
    await replaceText(page, body("After the deep one"));
    await expect(pages(page).first()).toContainText("After the deep one");

    await editor(page).fill(body("\\def\\x{\\x}\\x"));
    await expect(status(page)).toContainText("Compiling");
    // The page stays usable, and newer text gets a worker that works.
    await replaceText(page, body("After the endless one"));
    await expect(pages(page).first()).toContainText("After the endless one");
  });

  test("failed downloads are told and tried again", async ({ context, page }) => {
    let broken = "/texmf/files/";
    await context.route(/\/texmf\/files\/|pdfium.*\.wasm/, (route) =>
      route.request().url().includes(broken) ? route.abort() : route.fallback());
    await page.goto("./?compiler=engine", { waitUntil: "domcontentloaded" });
    await expect(status(page)).toContainText("Could not load the LaTeX format", { timeout: 60_000 });
    broken = "pdfium";
    await editor(page).fill("\\documentclass{article}\\begin{document}First words\\end{document}");
    await expect(pages(page).first()).toContainText("could not be drawn", { timeout: 60_000 });
    broken = "nothing";
    await replaceText(page, "\\documentclass{article}\\begin{document}Other words\\end{document}");
    await expect(pages(page).first()).toContainText("Other words");
    await expect(pages(page).first()).not.toContainText("could not be drawn");
  });

  test("the choice of the compiler is remembered", async ({ page }) => {
    await page.goto("./", { waitUntil: "domcontentloaded" });
    await expect(page.getByLabel("WebAssembly document preview")).toHaveAttribute("data-build-revision", /./);
    await page.getByRole("combobox", { name: /^Compiler/ }).selectOption("engine");
    await expect(pages(page)).toHaveCount(1, { timeout: 60_000 });
    await expect(preview(page)).toBeVisible();
    await page.reload({ waitUntil: "domcontentloaded" });
    await expect(preview(page)).toHaveAttribute("data-build-revision", "1", { timeout: 60_000 });
    await page.goto("./?compiler=wasi", { waitUntil: "domcontentloaded" });
    await expect(page.getByLabel("WebAssembly document preview")).toHaveAttribute("data-build-revision", /./);
    await expect(preview(page)).toHaveCount(0);
  });
});
