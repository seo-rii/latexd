import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate } from "node:timers/promises";

import { PreviewLatency } from "../src/lib/preview-latency.ts";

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
