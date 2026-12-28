import { execFileSync } from "node:child_process";
import { expect, type Page } from "@playwright/test";

// Three vector pages, red / green / blue. Keeping the stream and dictionary
// ASCII-only makes the string lengths valid byte offsets for the xref table.
export function panelPdf(): Buffer {
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 3 /Kids [3 0 R 5 0 R 7 0 R] >>"
  ];
  for (const rgb of ["1 0 0", "0 1 0", "0 0 1"]) {
    const paint = rgb + " rg\n12 12 156 216 re f\n";
    objects.push(
      "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 180 240] /Contents " +
        (objects.length + 2) + " 0 R >>",
      "<< /Length " + paint.length + " >>\nstream\n" + paint + "endstream"
    );
  }
  let pdf = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += (index + 1) + " 0 obj\n" + object + "\nendobj\n";
    return String(offset).padStart(10, "0") + " 00000 n \n";
  });
  const start = pdf.length;
  const count = objects.length + 1;
  pdf += "xref\n0 " + count + "\n0000000000 65535 f \n" + offsets.join("");
  pdf += "trailer\n<< /Size " + count + " /Root 1 0 R >>\nstartxref\n" + start + "\n%%EOF\n";
  return Buffer.from(pdf, "ascii");
}

// Check actual paint both in Chromium and in an independent PDF renderer.
// Count saturated pixels so margins, labels and blank pages cannot pass.
async function panelColor(page: Page, png: Buffer) {
  return page.evaluate(async (base64) => {
    const response = await fetch("data:image/png;base64," + base64);
    const bitmap = await createImageBitmap(await response.blob());
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 64;
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(bitmap, 0, 0, 64, 64);
    bitmap.close();
    const { data } = ctx.getImageData(0, 0, 64, 64);
    const counts = [0, 0, 0];
    for (let i = 0; i < data.length; i += 4) {
      const [r, g, b] = data.subarray(i, i + 3);
      if (r > 210 && g < 40 && b < 40) counts[0]++;
      if (g > 210 && r < 40 && b < 40) counts[1]++;
      if (b > 210 && r < 40 && g < 40) counts[2]++;
    }
    return ["red", "green", "blue"].filter((_, i) => counts[i] > 40).join(",");
  }, png.toString("base64"));
}

export async function expectPreviewPanels(page: Page, order: string[]) {
  const pages = page.locator(".display-list-page");
  await expect(pages).toHaveCount(order.length);
  for (const [index, color] of order.entries()) {
    const panel = pages.nth(index).locator("svg image");
    await expect(panel).toHaveCount(1);
    await expect.poll(async () => {
      const png = await panel.screenshot({ animations: "disabled", scale: "css" });
      return panelColor(page, png);
    }, { message: "SVG page " + (index + 1) }).toBe(color);
  }
}

export async function expectDownloadedPanels(page: Page, pdf: string, order: string[]) {
  const download = page.waitForEvent("download");
  await page.getByRole("link", { name: "Download PDF" }).click();
  await (await download).saveAs(pdf);
  const info = execFileSync("pdfinfo", [pdf], {
    encoding: "utf8", env: { ...process.env, LC_ALL: "C" }
  });
  expect(Number(info.match(/^Pages:\s+(\d+)/m)?.[1])).toBe(order.length);
  for (const [index, color] of order.entries()) {
    const png = execFileSync("pdftoppm", [
      "-f", String(index + 1), "-singlefile", "-png", "-scale-to", "160", pdf
    ]);
    expect(await panelColor(page, png), "PDF page " + (index + 1)).toBe(color);
  }
}
