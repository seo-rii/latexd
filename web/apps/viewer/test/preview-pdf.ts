import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";

// Use each platform's Chromium and Poppler on the same revision. Comparing
// only non-white pixels prevents empty paper from hiding missing content.
export async function comparePreviewPdf(page: Page) {
  const output = (file: string) => test.info().outputPath(file);
  const download = page.waitForEvent("download");
  await page.getByRole("link", { name: "Download PDF" }).click();
  const pdf = output("preview.pdf");
  await (await download).saveAs(pdf);
  const pages = page.locator(".display-list-page");
  const count = await pages.count();
  const info = execFileSync("pdfinfo", ["-f", "1", "-l", String(count), pdf], {
    encoding: "utf8", env: { ...process.env, LC_ALL: "C" }
  });
  expect(Number(info.match(/^Pages:\s+(\d+)/m)?.[1])).toBe(count);
  const sizes = [...info.matchAll(/^Page\s+\d+ size:\s+([\d.]+) x ([\d.]+) pts/gm)];
  expect(sizes).toHaveLength(count);
  expect(execFileSync("pdfinfo", ["-url", pdf], { encoding: "utf8" }))
    .toMatch(/^\s*4\s+Annotation\s+https:\/\/example\.com\/reference\s*$/m);
  await page.addStyleTag({ content: `
    .browser-preview__meta, .display-list-page__number,
    .display-list-page__diagnostics { visibility: hidden }
    .display-list-page, .browser-preview { background: white !important; box-shadow: none !important }
    .display-list-page * { filter: none !important; transition: none !important }
  ` });
  const metrics = [];
  for (let i = 0; i < count; i++) {
    const article = pages.nth(i);
    const svg = article.locator(":scope > svg");
    const [width, height] = await svg.evaluate((node) => {
      const box = (node as SVGSVGElement).viewBox.baseVal;
      return [box.width, box.height];
    });
    expect(Number(sizes[i][1])).toBeCloseTo(width, 2);
    expect(Number(sizes[i][2])).toBeCloseTo(height, 2);
    const w = Math.ceil(width);
    const h = Math.ceil(height);
    await article.evaluate((node, [w, h]) => {
      node.style.width = w + "px";
      node.style.height = h + "px";
      node.scrollIntoView({ block: "center" });
    }, [w, h]);
    const name = "page-" + (i + 1);
    const preview = await svg.screenshot({
      path: output(name + "-svg.png"), animations: "disabled", scale: "css"
    });
    execFileSync("pdftoppm", [
      "-f", String(i + 1), "-singlefile", "-png", "-scale-to-x", String(w),
      "-scale-to-y", String(h), pdf, output(name + "-pdf")
    ]);
    const raster = await readFile(output(name + "-pdf.png"));
    const scores = await page.evaluate(async (images) => {
      const [svg, pdf] = await Promise.all(images.map(async (data) => {
        const response = await fetch("data:image/png;base64," + data);
        const image = await createImageBitmap(await response.blob());
        const canvas = document.createElement("canvas");
        canvas.width = image.width;
        canvas.height = image.height;
        const ctx = canvas.getContext("2d")!;
        ctx.drawImage(image, 0, 0);
        const { data: pixels } = ctx.getImageData(0, 0, image.width, image.height);
        const ink = new Set<number>();
        let orange = 0, cream = 0;
        for (let p = 0; p < pixels.length; p += 4) {
          const r = pixels[p], g = pixels[p + 1], b = pixels[p + 2];
          if (r + g + b < 3 * 215) ink.add(p / 4);
          if (Math.abs(r - 217) < 8 && Math.abs(g - 107) < 8 && Math.abs(b - 54) < 8) orange++;
          if (r > 247 && Math.abs(g - 244) < 8 && Math.abs(b - 214) < 8) cream++;
        }
        return { w: image.width, h: image.height, ink, orange, cream };
      }));
      // A CSS box can straddle a pixel boundary. Allow two pixels for
      // capture rounding and differences between the two rasterizers.
      function coverage(a: typeof svg, b: typeof svg) {
        let matches = 0;
        eachPixel: for (const pixel of a.ink) {
          const x = pixel % a.w, y = Math.floor(pixel / a.w);
          for (let dy = -2; dy <= 2; dy++) {
            for (let dx = -2; dx <= 2; dx++) {
              if (x + dx >= 0 && x + dx < b.w && b.ink.has((y + dy) * b.w + x + dx)) {
                matches++;
                continue eachPixel;
              }
            }
          }
        }
        return matches / Math.max(1, a.ink.size);
      }
      return {
        svgSize: [svg.w, svg.h], pdfSize: [pdf.w, pdf.h],
        svgInk: svg.ink.size, pdfInk: pdf.ink.size,
        svgOrange: svg.orange, pdfOrange: pdf.orange,
        svgCream: svg.cream, pdfCream: pdf.cream,
        svgCoverage: coverage(svg, pdf), pdfCoverage: coverage(pdf, svg)
      };
    }, [preview.toString("base64"), raster.toString("base64")]);
    metrics.push(scores);
  }
  await writeFile(output("ink-coverage.json"), JSON.stringify(metrics, null, 2));
  return metrics;
}
