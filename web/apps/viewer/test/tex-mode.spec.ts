import { readFileSync } from "node:fs";

import { expect, test, type Page } from "@playwright/test";

import { unpack, zip } from "../src/lib/tex/archive.ts";

const text = (value: string) => new TextEncoder().encode(value);
const paper = (body: string) => [
  "\\documentclass{article}", "\\begin{document}", body, "\\end{document}", ""
].join("\n");

let problems: string[] = [];
// Firefox runs exceptions in this form, but advises to use the newer one, which older browsers do not know.
const NOT_A_PROBLEM = /WebAssembly exception handling 'try' instruction is deprecated/;

test.beforeEach(({ page }) => {
  problems = [];
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type()) && !NOT_A_PROBLEM.test(message.text())) {
      problems.push(message.text());
    }
  });
});

test.afterEach(() => {
  expect(problems).toEqual([]);
});

const status = (page: Page) => page.getByRole("status");
const pages = (page: Page) => page.getByRole("region", { name: "Typeset pages" });
const editor = (page: Page) => page.getByRole("textbox", { name: "LaTeX source" });

async function open(page: Page) {
  await page.goto("./");
  await expect(pages(page).locator("canvas").first()).toBeVisible({ timeout: 45_000 });
  await expect(status(page)).toHaveText(/^Typeset in /);
}

/** Puts the caret behind a word. The editor only has the lines around the visible ones. */
async function caretBehind(page: Page, word: string) {
  await expect.poll(() => editor(page).evaluate((content, wanted) => {
    const nodes = document.createTreeWalker(content, NodeFilter.SHOW_TEXT);
    for (let node = nodes.nextNode(); node; node = nodes.nextNode()) {
      const at = node.nodeValue!.indexOf(wanted);
      if (at >= 0) {
        (content as HTMLElement).focus();
        getSelection()!.collapse(node, at + wanted.length);
        return true;
      }
    }
    content.closest(".cm-scroller")!.scrollBy(0, 300);
    return false;
  }, word)).toBe(true);
}

test("the example is typeset by pdfTeX, and edits continue from a checkpoint", async ({ page }) => {
  await open(page);
  await expect(pages(page)).toHaveAttribute("data-pages", "2");
  await expect(pages(page)).toContainText("Typesetting Only What Changed");
  await expect(pages(page)).not.toContainText("[?]");
  await expect(page.getByText("No errors")).toHaveCount(0);

  await caretBehind(page, "write a new sentence in this section");
  await page.keyboard.type(" and see", { delay: 25 });
  await expect(pages(page)).toContainText("write a new sentence in this section and see");
  await expect(status(page)).toHaveText(/^Updated in .*, continuing at line \d+/);

  await page.keyboard.type("\\nosuchcommand");
  await page.getByRole("button", { name: "main.tex, line 30: Undefined control sequence." }).click();
  await expect(page.locator(".cm-errorLine")).toHaveCount(1);
  await caretBehind(page, "\\nosuchcommand");
  for (let index = 0; index < "\\nosuchcommand".length; index += 1) {
    await page.keyboard.press("Backspace");
  }
  await expect(page.locator(".cm-errorLine")).toHaveCount(0);
  await expect(page.getByText("Undefined control sequence")).toHaveCount(0);
});

test("a long document shows an edit before all pages are typeset", async ({ page, browserName }) => {
  // Long enough for the page to show something early. See `playwright.wasm.config.ts` about Firefox.
  const steps = browserName === "firefox" ? 200_000 : 600_000;
  await open(page);
  const parts = Array.from({ length: 14 }, (_, index) => `\\section{Part ${index}}\nText ${index} of the paper.\n\\slow\n\\clearpage`);
  await page.locator('input[accept*=".zip"]').setInputFiles({
    name: "main.tex",
    mimeType: "text/x-tex",
    buffer: Buffer.from(paper(parts.join("\n")).replace("\\begin", [
      "\\newcount\\steps",
      `\\newcommand{\\slow}{\\steps=0 \\loop\\ifnum\\steps<${steps} \\advance\\steps by 1 \\repeat}`,
      "\\begin"
    ].join("\n")))
  });
  await expect(status(page)).toHaveText("Typesetting the other pages…");
  await expect(status(page)).toHaveText(/^Typeset in /, { timeout: 30_000 });
  await expect(pages(page)).toHaveAttribute("data-pages", "14");

  await caretBehind(page, "Text 0");
  await page.keyboard.type(" is new");
  await expect(pages(page)).toContainText("Text 0 is new of the paper");
  await expect(status(page)).toHaveText(/^Updated in .* Typesetting the other pages…$/);
  await expect(pages(page)).toHaveAttribute("data-pages", "14");
  await expect(status(page)).toHaveText(/^Updated in .*, all pages in .*, continuing at line \d+\.$/, { timeout: 30_000 });

  // Every key starts a build, and stops the one before.
  const typed = page.keyboard.type(" and it is still growing while it is read", { delay: 130 });
  await expect(pages(page)).toContainText("Text 0 is new and");
  await expect(editor(page)).not.toContainText("while it is read");
  await typed;
  await expect(pages(page)).toContainText("while it is read of the paper");
});

test("a click on a page finds the source", async ({ page }) => {
  await open(page);
  await pages(page).getByText("The Gaussian integral has a closed form").click();
  await expect(editor(page)).toBeFocused();
  await expect(page.locator(".cm-activeLine")).toContainText("The Gaussian integral has a closed form");
});

test("a paper in an archive is opened, edited and saved", async ({ page }) => {
  await open(page);
  const archive = page.locator('input[accept*=".zip"]');
  await archive.setInputFiles({
    name: "paper.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(zip({
      "paper/main.tex": text(paper("\\input{sections/one}")),
      "paper/sections/one.tex": text("A paper of one sentence.\n")
    }))
  });
  await expect(pages(page)).toContainText("A paper of one sentence.");
  await page.getByLabel("File", { exact: true }).selectOption("sections/one.tex");
  await caretBehind(page, "A paper of one");
  await page.keyboard.type(" short");
  await expect(pages(page)).toContainText("A paper of one short sentence.");

  const [download] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Save source" }).click()
  ]);
  expect(download.suggestedFilename()).toBe("main.zip");
  const saved = await unpack("main.zip", new Uint8Array(readFileSync((await download.path())!)));
  expect(new TextDecoder().decode(saved["sections/one.tex"])).toBe("A paper of one short sentence.\n");

  await archive.setInputFiles({ name: "notes.zip", mimeType: "application/zip", buffer: Buffer.from(zip({ "a.txt": text("a") })) });
  await expect(status(page)).toHaveText(/No LaTeX document was found/);
  await page.getByRole("button", { name: "Show the example" }).click();
  await expect(pages(page)).toContainText("Typesetting Only What Changed");
});

test("a package that is not available is named", async ({ page }) => {
  await open(page);
  await page.locator('input[accept*=".zip"]').setInputFiles({
    name: "main.tex",
    mimeType: "text/x-tex",
    buffer: Buffer.from(paper("x").replace("\\begin", "\\usepackage{nosuchpackage}\n\\begin"))
  });
  await expect(page.getByText("nosuchpackage.sty is not among the packages of this page")).toBeVisible();
  await expect(status(page)).toHaveText("No pages were produced.");
});

for (const [name, title, preamble, body] of [
  ["xelatex", "XeLaTeX", "", "\\ifxetex XeTeX\\fi{}"],
  ["lualatex", "LuaLaTeX", "\\usepackage{luacode}\n", "\\directlua{tex.print('LuaTeX')}"]
]) {
  test(`a document with OpenType fonts is typeset by ${title}, and edits continue from a checkpoint`, async ({ page }) => {
    await open(page);
    await expect(page.getByLabel("Program")).toHaveText(/Automatic \(pdfLaTeX\)/);
    await page.locator('input[accept*=".zip"]').setInputFiles({
      name: "main.tex",
      mimeType: "text/x-tex",
      buffer: Buffer.from(paper(`${body} says “Größe, αβγ”.\n\n\\section{Greek}\nAn old sentence.`).replace(
        "\\begin", () => `${preamble}\\usepackage{iftex}\n\\usepackage{fontspec}\n\\setmainfont{TeX Gyre Pagella}\n\\begin`
      ))
    });
    await expect(page.getByText(`Loading ${title} and its fonts.`)).toBeVisible();
    await expect(pages(page)).toContainText("TeX says “Größe, αβγ”.", { timeout: 45_000 });
    await expect(page.getByLabel("Program")).toHaveText(new RegExp(`Automatic \\(${title}\\)`));
    await expect(status(page)).toHaveText(/^Typeset in /);
    await caretBehind(page, "An old");
    await page.keyboard.type(" but good");
    await expect(pages(page)).toContainText("An old but good sentence.");
    await expect(status(page)).toHaveText(/^Updated in .*, continuing at line \d+/);

    // It can also be told what to use.
    await page.getByLabel("Program").selectOption("pdflatex");
    await expect(status(page)).toHaveText("No pages were produced.", { timeout: 45_000 });
    await page.getByLabel("Program").selectOption(name);
    await expect(pages(page)).toContainText("An old but good sentence.", { timeout: 45_000 });
  });
}

test("the program changes when a package needs another one", async ({ page }) => {
  await open(page);
  await page.locator('input[accept*=".zip"]').setInputFiles({
    name: "paper.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(zip({
      "main.tex": text(paper("An old sentence.").replace("\\begin", () => "\\usepackage{house}\n\\begin")),
      "house.sty": text("\\RequirePackage{fontspec}\n")
    }))
  });
  await expect(pages(page)).toContainText("An old sentence.", { timeout: 45_000 });
  await expect(page.getByLabel("Program")).toHaveText(/Automatic \(XeLaTeX\)/);
  await expect(status(page)).toHaveText(/^Typeset in /);
  await caretBehind(page, "An old");
  await page.keyboard.type(" but good");
  await expect(pages(page)).toContainText("An old but good sentence.");
  await expect(status(page)).toHaveText(/^Updated in .*, continuing at line \d+/);
});

test("a document with PSTricks is typeset by LaTeX with dvips", async ({ page }) => {
  await open(page);
  await page.locator('input[accept*=".zip"]').setInputFiles({
    name: "main.tex",
    mimeType: "text/x-tex",
    buffer: Buffer.from(paper(
      "An old sentence.\n\n\\begin{pspicture}(4,3)\\psframe(0,0)(4,3)\\rput(2,1.5){Inside}\\end{pspicture}"
    ).replace("\\begin", () => "\\usepackage{pstricks}\n\\begin"))
  });
  await expect(pages(page)).toContainText("Inside", { timeout: 45_000 });
  await expect(page.getByLabel("Program")).toHaveText(/Automatic \(LaTeX with dvips\)/);
  await expect(status(page)).toHaveText(/^Typeset in /);
  await caretBehind(page, "An old");
  await page.keyboard.type(" but good");
  await expect(pages(page)).toContainText("An old but good sentence.");
  await expect(status(page)).toHaveText(/^Updated in .*, continuing at line \d+/);
});

test("the bibliography of a document with BibLaTeX is made by Biber", async ({ page }) => {
  await open(page);
  await page.locator('input[accept*=".zip"]').setInputFiles({
    name: "paper.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(zip({
      "main.tex": text(paper("An old sentence cites \\textcite{knuth}.\n\n\\printbibliography").replace(
        "\\begin", () => "\\usepackage[style=authoryear]{biblatex}\n\\addbibresource{refs.bib}\n\\begin"
      )),
      "refs.bib": text("@book{knuth, author = {Donald E. Knuth}, title = {A Book}, publisher = {Addison-Wesley}, year = 1984}\n")
    }))
  });
  await expect(pages(page)).toContainText("An old sentence cites Knuth (1984).", { timeout: 45_000 });
  await expect(pages(page)).toContainText("Knuth, Donald E. (1984). A Book. Addison-Wesley.");
  await caretBehind(page, "An old");
  await page.keyboard.type(" but good");
  await expect(pages(page)).toContainText("An old but good sentence cites Knuth (1984).");
});

test("a phone shows the source or pages that fit its width", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("./");
  await expect(editor(page)).toBeVisible();
  await page.getByRole("button", { name: "Pages" }).click();
  await expect(editor(page)).toBeHidden();
  const canvas = pages(page).locator("canvas").first();
  await expect(canvas).toBeVisible({ timeout: 45_000 });
  const width = await canvas.evaluate((element) => element.getBoundingClientRect().width);
  expect(width).toBeGreaterThan(340);
  expect(width).toBeLessThanOrEqual(390);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});
