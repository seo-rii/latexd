import test from "node:test";
import assert from "node:assert/strict";

import { PageDrawings, type PageDrawing } from "../src/page-drawings.ts";

function setup() {
  const calls: { url: string; scale: number; resolve(page: PageDrawing): void; reject(error: Error): void }[] = [];
  const changes: unknown[] = [];
  const drawings = new PageDrawings(
    (url, scale) => new Promise((resolve, reject) => { calls.push({ url, scale, resolve, reject }); }),
    (pageId, size) => { changes.push([pageId, size]); }
  );
  const shown: unknown[] = [];
  const canvas = {
    width: 0, height: 0, dataset: {} as DOMStringMap,
    getContext: () => ({ transferFromImageBitmap: (bitmap: unknown) => { shown.push(bitmap); } })
  } as unknown as HTMLCanvasElement;
  const text = { textContent: "" } as HTMLElement;
  const request = (scale: number, pageId = "a") =>
    drawings.request({ pageId, pdfUrl: `/${pageId}.pdf`, canvas, text, scale });
  const page = (width: number) => {
    const bitmap = { width, height: 2 * width, closed: false, close() { this.closed = true; } };
    return { bitmap: bitmap as unknown as ImageBitmap & { closed: boolean }, text: `at ${width}`, width: 50, height: 100 };
  };
  return { drawings, calls, changes, shown, canvas, text, request, page };
}

test("a page is drawn once for each scale, and the last request wins", async () => {
  const { drawings, calls, changes, shown, canvas, text, request, page } = setup();
  request(1);
  request(1);
  request(2);
  assert.deepEqual(calls.map(({ url, scale }) => [url, scale]), [["/a.pdf", 1], ["/a.pdf", 2]]);
  const [late, wanted] = [page(50), page(100)];
  calls[1].resolve(wanted);
  calls[0].resolve(late);
  await drawings.settled();
  assert.deepEqual(shown, [wanted.bitmap]);
  assert.equal(late.bitmap.closed, true);
  assert.deepEqual([canvas.width, canvas.height, canvas.dataset.drawn], [100, 200, "true"]);
  assert.equal(text.textContent, "at 100");
  assert.deepEqual(changes, [["a", { width: 50, height: 100 }]]);
});

test("a page that is far away gives up its picture and is drawn again later", async () => {
  const { drawings, calls, canvas, request, page } = setup();
  request(1);
  calls[0].resolve(page(50));
  await drawings.settled();
  drawings.release("a", canvas);
  assert.deepEqual([canvas.width, canvas.dataset.drawn], [0, undefined]);
  request(1);
  assert.equal(calls.length, 2);
});

test("two failures leave the page to the browser", async () => {
  const { drawings, calls, changes, request } = setup();
  for (const last of [false, true]) {
    request(1);
    calls.at(-1)!.reject(new Error("HTTP 404"));
    await drawings.settled();
    assert.equal(drawings.canDraw("a"), !last);
  }
  request(1);
  assert.equal(calls.length, 2);
  assert.deepEqual(changes, [["a", null], ["a", null]]);
  assert.equal(drawings.canDraw("b"), true);
});
