import { expect, test, type Page } from "@playwright/test";

/** A small PDF. Each page shows its text and can link to a destination of another file. */
function pdf(pages: Array<{ text: string; link?: string }>, destinations: Record<string, number> = {}) {
  const objects: string[] = ["", "", "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"];
  const kids: number[] = [];
  for (const { text, link } of pages) {
    const content = `BT /F 24 Tf 72 700 Td (${text}) Tj ET 0.2 0.4 0.8 rg 72 100 200 80 re f`;
    objects.push(`<</Length ${content.length}>>stream\n${content}\nendstream`);
    const annotation = link
      ? `/Annots[<</Type/Annot/Subtype/Link/Rect[72 690 300 730]/A<</S/GoToR/F(../../../latest.pdf)/D(${link})>>>>]`
      : "";
    objects.push(
      `<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents ${objects.length} 0 R`
      + `/Resources<</Font<</F 3 0 R>>>>${annotation}>>`
    );
    kids.push(objects.length);
  }
  const names = Object.entries(destinations)
    .map(([name, page]) => `(${name})[${kids[page]} 0 R/XYZ 72 742 null]`).join("");
  objects[0] = `<</Type/Catalog/Pages 2 0 R/Names<</Dests<</Names[${names}]>>>>>>`;
  objects[1] = `<</Type/Pages/Count ${kids.length}/Kids[${kids.map((kid) => `${kid} 0 R`).join(" ")}]>>`;
  let body = "%PDF-1.5\n";
  const offsets = objects.map((object, index) => {
    const offset = body.length;
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const table = offsets.map((offset) => `${String(offset).padStart(10, "0")} 00000 n \n`).join("");
  return Buffer.from(
    `${body}xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${table}`
    + `trailer<</Size ${objects.length + 1}/Root 1 0 R>>\nstartxref\n${body.length}\n%%EOF`,
    "latin1"
  );
}

/** Serves a preview of an external TeX engine, whose pages are PDFs without SVG. */
async function openPreview(page: Page, texts: string[]) {
  const requests: string[] = [];
  let pages = texts.map((text, index) => ({ id: `p${index}`, text }));
  let rev = 1;
  const artifacts = () => pages.map(({ id }) => ({
    page_id: id, pdf_url: `/artifacts/rev/1/pages/${id}.pdf`, svg_url: null
  }));
  const manifest = () => ({
    pdf_url: `/artifacts/rev/${rev}/main.pdf`,
    page_ids: pages.map(({ id }) => id),
    page_artifacts: artifacts(),
    source_snapshot: [{ file: "main.tex", content: "first\nsecond\n", line_count: 2 }],
    render_ir_artifacts: null
  });
  await page.route("**/artifacts/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    requests.push(path);
    if (path.endsWith("main.pdf")) {
      await route.fulfill({
        contentType: "application/pdf",
        body: pdf(pages, { "section.3": 2 })
      });
      return;
    }
    const id = path.slice(path.lastIndexOf("/") + 1, -4);
    const found = pages.find((candidate) => candidate.id === id);
    if (!found || id.startsWith("broken")) {
      await route.fulfill({ contentType: "application/pdf", body: "not a PDF" });
      return;
    }
    await route.fulfill({
      contentType: "application/pdf",
      body: pdf([{ text: found.text, link: "section.3" }])
    });
  });
  await page.route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith("/api/state")) {
      await route.fulfill({
        json: {
          preview_protocol_version: 1, current_rev: rev, last_applied_rev: rev,
          building: false, last_build_succeeded: true, changed_files: [], diagnostics: [],
          page_count: pages.length, editor_bridge_enabled: false, ...manifest()
        }
      });
      return;
    }
    await route.fulfill({ status: 404, json: {} });
  });
  let send = (_: object) => {};
  await page.routeWebSocket("**/ws", (socket) => {
    send = (message) => socket.send(JSON.stringify(message));
  });
  await page.goto("./");
  return {
    requests,
    async change(index: number, id: string, text: string) {
      pages = pages.map((entry, position) => position === index ? { id, text } : entry);
      send({ type: "build_started", rev: rev + 1, changed_files: ["main.tex"] });
      const base = rev;
      rev += 1;
      send({
        type: "preview_committed", base_preview_rev: base, new_preview_rev: rev,
        ops: [{ op: "replace_page", index, page_id: id, pdf_url: `/artifacts/rev/1/pages/${id}.pdf` }],
        ...manifest()
      });
      send({ type: "build_finished", rev, success: true });
    }
  };
}

const card = (page: Page, index: number) => page.locator(".page-card").nth(index);
const drawn = (page: Page, index: number, id: string) =>
  expect(card(page, index).locator(".page-pdf"))
    .toHaveAttribute("data-drawn", `/artifacts/rev/1/pages/${id}.pdf`);
const scrollTop = (page: Page) => page.locator("#frame").evaluate((frame) => frame.scrollTop);

test("only the changed page of an external preview is loaded again", async ({ page }) => {
  const preview = await openPreview(page, ["One", "Two", "Three", "Four", "Five", "Six"]);
  await drawn(page, 0, "p0");
  await drawn(page, 1, "p1");
  await expect(card(page, 0).locator(".page-pdf__text")).toContainText("One");
  await expect(card(page, 0).locator(".page-frame")).toBeHidden();
  const size = await card(page, 5).locator(".page-stage").boundingBox();
  expect([size?.width, size?.height], "unseen pages have the usual size").toEqual([595, 842]);
  expect(preview.requests, "pages far below are not loaded").not.toContain("/artifacts/rev/1/pages/p5.pdf");

  // The blue rectangle proves that something is painted, not just loaded.
  const pixel = () => card(page, 0).locator("canvas").evaluate((canvas: HTMLCanvasElement) => {
    const ratio = canvas.width / 595;
    const data = canvas.getContext("2d")!.getImageData(100 * ratio, (842 - 140) * ratio, 1, 1).data;
    return [...data];
  });
  expect(await pixel()).toEqual([51, 102, 204, 255]);

  // Watch for a moment without a picture while the page is exchanged.
  await card(page, 0).evaluate((node) => {
    const gaps: number[] = [];
    (window as any).gaps = gaps;
    new MutationObserver(() => {
      if (!node.querySelector("canvas") || !node.isConnected) gaps.push(performance.now());
    }).observe(node.parentElement!, { childList: true, subtree: true });
  });
  preview.requests.length = 0;
  await preview.change(0, "p0-edited", "One edited");
  await drawn(page, 0, "p0-edited");
  await expect(card(page, 0).locator(".page-pdf__text")).toContainText("One edited");
  expect(preview.requests).toEqual(["/artifacts/rev/1/pages/p0-edited.pdf"]);
  expect(await page.evaluate(() => (window as any).gaps)).toEqual([]);
  expect(await scrollTop(page)).toBe(0);
});

test("links of single pages lead to their place in the preview", async ({ page }) => {
  await openPreview(page, ["One", "Two", "Three", "Four"]);
  await drawn(page, 0, "p0");
  const link = card(page, 0).locator(".page-pdf__link");
  await expect(link).toHaveAttribute("href", "#section.3");
  await link.click();
  await drawn(page, 2, "p2");
  await expect(page.locator("#page-label")).toHaveText("3 / 4");
  const top = await card(page, 2).locator(".page-stage").evaluate((stage) =>
    stage.getBoundingClientRect().top - stage.closest("#frame")!.getBoundingClientRect().top);
  // The destination is 100 points below the top of the page.
  expect(Math.round(top + 100)).toBe(24);
});

test("zooming draws again and unreadable pages fall back to a frame", async ({ page }) => {
  const preview = await openPreview(page, ["One", "Two"]);
  await drawn(page, 0, "p0");
  const width = () => card(page, 0).locator("canvas").evaluate((canvas: HTMLCanvasElement) => canvas.width);
  const before = await width();
  await page.locator("#zoom-in").click();
  await expect.poll(width).toBeGreaterThan(before);
  expect(preview.requests.filter((path) => path.endsWith("/p0.pdf"))).toHaveLength(1);

  await preview.change(1, "broken", "");
  await expect(card(page, 1).locator(".page-frame")).toBeVisible();
  await expect(card(page, 0).locator("canvas")).toBeVisible();
  await preview.change(1, "p1-repaired", "Two repaired");
  await drawn(page, 1, "p1-repaired");
  await expect(card(page, 1).locator(".page-frame")).toBeHidden();
});
