import test from "node:test";
import assert from "node:assert/strict";

import { createPdfPageClient, type PdfPageRequest } from "../src/lib/pdf-page-client.ts";

test("pages are drawn by one worker, and a new one follows a failed one", async () => {
  const workers: any[] = [];
  const client = createPdfPageClient("http://host/viewer/", () => {
    const worker = {
      sent: [] as PdfPageRequest[], ended: false, onmessage: null, onerror: null,
      postMessage(message: PdfPageRequest) { this.sent.push(message); },
      terminate() { this.ended = true; }
    };
    workers.push(worker);
    return worker as any;
  });
  assert.equal(workers.length, 0);
  const pages = [client.draw("/artifacts/a.pdf", 1), client.draw("/artifacts/b.pdf", 2)];
  assert.equal(workers.length, 1);
  assert.deepEqual(workers[0].sent, [
    { id: 1, url: "http://host/artifacts/a.pdf", scale: 1 },
    { id: 2, url: "http://host/artifacts/b.pdf", scale: 2 }
  ]);
  workers[0].onmessage({ data: { id: 2, page: { text: "b" } } });
  workers[0].onmessage({ data: { id: 1, error: "HTTP 404" } });
  assert.deepEqual(await pages[1], { text: "b" });
  await assert.rejects(pages[0], /HTTP 404/);

  const lost = client.draw("/artifacts/c.pdf", 1);
  workers[0].onerror();
  await assert.rejects(lost, /failed/);
  assert.equal(workers[0].ended, true);
  const closed = client.draw("/artifacts/c.pdf", 1);
  assert.equal(workers.length, 2);
  client.destroy();
  await assert.rejects(closed, /closed/);
});
