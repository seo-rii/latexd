import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate } from "node:timers/promises";

import { PreviewLatency, waitForPreviewPaint } from "../src/lib/preview-latency.ts";

const file = "private.tex";
const content = "private edit";

function daemon(rev: number, source = content) {
  return {
    currentRev: rev,
    lastAppliedRev: rev,
    building: false,
    lastBuildSucceeded: true,
    changedFiles: [file],
    pageIds: ["cover", String(rev)],
    sourceFiles: { [file]: { rev, content: source } }
  };
}

test("only a newer accepted snapshot with matching source starts a paint measurement", async () => {
  let now = 100;
  const paints: string[][] = [];
  const latency = new PreviewLatency(async (_, pages) => {
    paints.push([...pages]);
    return true;
  }, () => now);
  latency.daemonState(daemon(1));
  latency.input(file, 50);
  latency.input(file, 90);
  now = 340;
  latency.submit("daemon", 1, file, content, 2);
  assert.ok(!JSON.stringify(latency.snapshot()).includes("private"));
  latency.daemonState(daemon(2));
  latency.daemonState(daemon(3, "other edit"));
  latency.daemonState({ ...daemon(4), sourceFiles: daemon(2).sourceFiles });
  assert.deepEqual(paints, []);
  now = 390;
  latency.daemonState(daemon(5));
  latency.daemonState(daemon(5));
  assert.deepEqual(paints, [["5"]]);
  assert.deepEqual(latency.snapshot().samples, []);
  now = 415;
  await setImmediate();
  assert.deepEqual(latency.snapshot().samples, [{
    mode: "daemon",
    revision: 5,
    inputs: 2,
    firstEditToVisibleMs: 365,
    editToSubmitMs: 250,
    submitToCommitMs: 50,
    commitToVisibleMs: 25,
    editToVisibleMs: 325
  }]);
});

test("an insertion cannot count an unchanged visible page as newly painted", async () => {
  const candidates: string[][] = [];
  const latency = new PreviewLatency(async (_, pages) => {
    candidates.push([...pages]);
    return pages.has("visible");
  });
  latency.daemonState({ ...daemon(1), pageIds: ["cover", "visible"] });
  latency.input(file, 1);
  latency.submit("daemon", 1, file, content, 1);
  latency.daemonState({ ...daemon(2), pageIds: ["cover", "inserted", "visible"] });
  await setImmediate();
  assert.deepEqual(candidates, [["inserted"]]);
  assert.equal(latency.snapshot().excluded.notVisible, 1);
  assert.deepEqual(latency.snapshot().samples, []);
});

test("deleting or moving existing WASI pages produces no new paint candidate", async () => {
  const latency = new PreviewLatency(async () => true);
  for (const pages of [["last"], ["last", "first"]]) {
    latency.input(file, 1);
    latency.submit("wasi", 2, file, content);
    latency.wasiCommitted(2, ["first", "last"], pages);
    await setImmediate();
  }
  assert.equal(latency.snapshot().excluded.unchanged, 2);
  assert.deepEqual(latency.snapshot().samples, []);
});

test("a second visible page can finish painting when the first decode loses its target", async (t) => {
  const bounds = () => ({ left: 0, top: 0, right: 200, bottom: 200 });
  class Image {
    isConnected = true;
    src = "page.svg";
    getBoundingClientRect = bounds;
    async decode() {}
  }
  const first = new Image();
  const second = new Image();
  const viewport = {
    getBoundingClientRect: bounds,
    querySelectorAll: () => [first, second].map((image, index) => ({
      dataset: { pageId: String(index) },
      querySelector: () => image
    }))
  };
  const root = { querySelector: () => ({ shadowRoot: { querySelector: () => viewport } }) };
  const globals = {
    document: { hidden: false },
    innerWidth: 200,
    innerHeight: 200,
    HTMLImageElement: Image,
    requestAnimationFrame: (callback: () => void) => setImmediate().then(() => {
      first.isConnected = false;
      callback();
    })
  };
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => original
      ? Object.defineProperty(globalThis, key, original)
      : Reflect.deleteProperty(globalThis, key));
  }
  const wait = () => waitForPreviewPaint(
    root as unknown as ParentNode, "daemon", new Set(["0", "1"]), new AbortController().signal
  );
  assert.equal(await wait(), true);
  second.decode = async () => { second.src = "replacement.svg"; };
  assert.equal(await wait(), false);
});

test("a new edit or revision cancels an outstanding paint and ignores late completions", async () => {
  const paints: AbortSignal[] = [];
  const latency = new PreviewLatency(async (_, __, signal) => {
    paints.push(signal);
    return true;
  });
  latency.input(file, 1);
  latency.submit("daemon", 1, file, content);
  latency.daemonState(daemon(1));
  latency.daemonState(daemon(2));
  latency.input(file, 2);
  latency.submit("wasi", 1, file, content);
  latency.wasiCommitted(1, [], ["first"]);
  latency.input(file, 3);
  latency.submit("wasi", 2, file, content);
  latency.failed("wasi", 1);
  latency.wasiCommitted(1, [], ["obsolete"]);
  latency.wasiCommitted(2, ["first"], ["second"]);
  await setImmediate();
  assert.deepEqual(paints.map((paint) => paint.aborted), [true, true, false]);
  assert.equal(latency.snapshot().excluded.superseded, 2);
  assert.deepEqual(latency.snapshot().samples.map((sample) => sample.revision), [2]);
});

test("failed builds, unchanged pages, and invisible or broken images are excluded", async () => {
  const latency = new PreviewLatency(async (_, pages) => {
    if (pages.has("broken")) throw new Error("decode failed");
    return false;
  });
  latency.input(file, 1);
  latency.submit("daemon", 1, file, content);
  latency.daemonState({ ...daemon(0), currentRev: 1, lastBuildSucceeded: false });
  latency.input(file, 2);
  latency.submit("wasi", 2, file, content);
  latency.failed("wasi", 2);
  for (const page of ["original", "offscreen", "broken"]) {
    latency.input(file, 3);
    latency.submit("wasi", 3, file, content);
    latency.wasiCommitted(3, ["original"], [page]);
    await setImmediate();
  }
  const result = latency.snapshot();
  assert.equal(result.pending, false);
  assert.equal(result.excluded.failed, 2);
  assert.equal(result.excluded.unchanged, 1);
  assert.equal(result.excluded.notVisible, 2);
  assert.equal(result.p95Ms, null);
  assert.deepEqual(result.samples, []);
});

test("an unrelated failed daemon build cannot suppress a later exact source match", async () => {
  const latency = new PreviewLatency(async () => true);
  latency.input(file, 1);
  latency.submit("daemon", 1, file, content);
  latency.daemonState({ ...daemon(0), currentRev: 1, lastBuildSucceeded: false });
  latency.daemonState(daemon(2));
  await setImmediate();
  assert.equal(latency.snapshot().samples[0].revision, 2);
  assert.equal(latency.snapshot().excluded.failed, 0);
});

test("only the latest 100 samples contribute to nearest-rank percentiles", async () => {
  let now = 1;
  const latency = new PreviewLatency(async () => true, () => now);
  for (let i = 1; i <= 101; i++) {
    latency.input(file, now);
    latency.submit("wasi", i, file, content);
    latency.wasiCommitted(i, [], ["changed"]);
    now += i;
    await setImmediate();
  }
  const result = latency.snapshot();
  assert.equal(result.samples.length, 100);
  assert.equal(result.p50Ms, 51);
  assert.equal(result.p95Ms, 96);
  result.samples[0].revision = 0;
  assert.equal(latency.snapshot().samples[0].revision, 2);
});

test("slow WASI edits retain the full compile duration and still require a visible paint", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let now = 100;
  const latency = new PreviewLatency(async () => true, () => now);
  latency.input(file, now);
  latency.submit("wasi", 2, file, content);
  now += 45_000;
  t.mock.timers.tick(45_000);
  assert.equal(latency.snapshot().pending, true);
  latency.wasiCommitted(2, ["first"], ["second"]);
  now += 5;
  await setImmediate();
  assert.equal(latency.snapshot().samples[0].editToVisibleMs, 45_005);
  assert.equal(latency.snapshot().excluded.timedOut, 0);

  latency.input(file, now);
  latency.submit("wasi", 3, file, content);
  t.mock.timers.tick(120_000);
  latency.failed("wasi", 3);
  assert.equal(latency.snapshot().excluded.failed, 1);
  assert.equal(latency.snapshot().samples.length, 1);
});

test("missing WASI callbacks, stalled paints and daemon builds remain bounded", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let paint: AbortSignal | undefined;
  const latency = new PreviewLatency((_, __, signal) => {
    paint = signal;
    return new Promise<boolean>(() => {});
  });
  latency.input(file, 1);
  latency.submit("wasi", 1, file, content);
  t.mock.timers.tick(150_000);
  assert.equal(latency.snapshot().excluded.timedOut, 1);
  latency.input(file, 2);
  latency.submit("wasi", 2, file, content);
  latency.wasiCommitted(2, [], ["changed"]);
  t.mock.timers.tick(30_000);
  assert.equal(paint?.aborted, true);
  assert.equal(latency.snapshot().excluded.timedOut, 2);
  latency.input(file, 3);
  latency.submit("daemon", 3, file, content);
  t.mock.timers.tick(30_000);
  assert.equal(latency.snapshot().excluded.timedOut, 3);
  assert.deepEqual(latency.snapshot().samples, []);
});
