import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate } from "node:timers/promises";

import { EditScheduler } from "../src/lib/edit-scheduler.ts";

test("an idle local preview submits on the next task and interrupted bursts still debounce", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const saves: string[] = [];
  let value = "before binding";
  const scheduler = new EditScheduler(async () => { saves.push(value); });
  scheduler.schedule(true);
  assert.deepEqual(saves, []);
  value = "bound";
  t.mock.timers.tick(0);
  await setImmediate();
  assert.deepEqual(saves, ["bound"]);

  scheduler.schedule(); // cancelled an in-flight worker
  t.mock.timers.tick(20);
  value = "newest";
  scheduler.schedule(true);
  t.mock.timers.tick(39);
  assert.deepEqual(saves, ["bound"]);
  t.mock.timers.tick(1);
  await setImmediate();
  assert.deepEqual(saves, ["bound", "newest"]);
  scheduler.schedule(true);
  scheduler.cancel();
  t.mock.timers.tick(500);
  assert.equal(saves.length, 2);
});

test("edits share a 40 ms trailing timer with a 200 ms continuous typing limit", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const saves: string[] = [];
  let value = "a";
  const scheduler = new EditScheduler(async () => { saves.push(value); });
  scheduler.schedule();
  t.mock.timers.tick(30);
  value = "ab";
  scheduler.schedule();
  t.mock.timers.tick(39);
  assert.deepEqual(saves, []);
  t.mock.timers.tick(1);
  assert.deepEqual(saves, ["ab"]);
  await setImmediate();

  for (let i = 0; i < 10; i++) {
    value += ".";
    scheduler.schedule();
    assert.equal(saves.length, 1);
    t.mock.timers.tick(20);
  }
  t.mock.timers.tick(500);
  await setImmediate();
  assert.deepEqual(saves, ["ab", value]);
  assert.equal(scheduler.busy, false);
});

test("a busy writer coalesces all later edits into one ordered save, including undo", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const saves: string[] = [];
  let value = "initial edit";
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const scheduler = new EditScheduler(async () => {
    saves.push(value);
    await held;
  });
  const first = scheduler.flush();
  assert.equal(scheduler.busy, true);
  for (const edit of ["second", "third", "original"]) {
    value = edit;
    scheduler.schedule();
    t.mock.timers.tick(100);
  }
  assert.deepEqual(saves, ["initial edit"]);
  assert.equal(scheduler.flush(), first);
  release();
  await first;
  assert.deepEqual(saves, ["initial edit", "original"]);
  assert.equal(scheduler.busy, false);
});

test("manual save bypasses both timers and cancelling a queued edit prevents a trailing save", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let count = 0;
  const scheduler = new EditScheduler(async () => { count++; });
  scheduler.schedule();
  const saving = scheduler.flush();
  assert.equal(count, 1);
  scheduler.schedule();
  t.mock.timers.tick(50);
  scheduler.cancel();
  await saving;
  scheduler.schedule();
  scheduler.cancel();
  t.mock.timers.tick(500);
  assert.equal(count, 1);
});
