import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import { gzipSync } from "node:zlib";

import { initialBrowserEntry } from "../src/lib/browser-entry.ts";
import { decodeBrowserSource } from "../src/lib/browser-source.ts";
import { BrowserCompilerClient, type BrowserCompilerWorker } from "../src/lib/browser-compiler-client.ts";
import { createModuleLoader } from "../src/lib/browser-compiler-module.ts";
import { encodePages } from "../src/lib/browser-compiler-protocol.ts";
import type { BrowserCompileRequest, BrowserCompileResponse, BrowserCompileResult, BrowserWorkerMessage } from "../src/lib/browser-compiler-protocol.ts";

const emptyWasm = Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0);
const module = new WebAssembly.Module(emptyWasm);
const loadModule = async () => module;

test("project text preserves UTF-8 spans when recovering Western single bytes", () => {
  const encode = (value: string) => new TextEncoder().encode(value);
  assert.equal(decodeBrowserSource(encode("\ufeff예제 � π")), "예제 � π");
  const mixed = Uint8Array.of(...encode("\ufeffCaf"), 0xe9, ...encode(" π "), 0x92, ...encode(" fin"));
  const original = mixed.slice();
  assert.equal(decodeBrowserSource(mixed), "Café π ’ fin");
  assert.deepEqual(mixed, original);
  const truncated = Uint8Array.of(0xa0, ...encode("🎨\ufeff�"), 0xc3, 0xc3, 0xa9, 0xe2, 0x82);
  assert.equal(decodeBrowserSource(truncated), "\u00a0🎨\ufeff�Ãéâ‚");
});

test("directory imports prefer an entry document over alphabetically earlier fragments", () => {
  const project = {
    "abstract.tex": "% \\documentclass{letter}\nBody",
    "appendix.tex": "\\begin{document}",
    "old/example.tex": "\\documentclass{book}\n\\begin{document}",
    "paper.tex": "  \\documentclass[11pt]{article}\n\\begin {document}",
    "paper.sty": "\\documentclass{ignored}"
  };
  assert.equal(initialBrowserEntry(project), "paper.tex");
  assert.equal(initialBrowserEntry({ ...project, "main.tex": "An included chapter" }), "paper.tex");
  assert.equal(initialBrowserEntry({ "a.tex": "A", "main.tex": "B" }), "main.tex");
  assert.equal(initialBrowserEntry({ ...project, "main.tex": "\\input{paper}" }), "main.tex");
  assert.equal(initialBrowserEntry({ "a.tex": "", "b.TEX": "\\documentstyle{report}" }), "b.TEX");
  assert.equal(initialBrowserEntry({ "a.cls": "", "b.sty": "" }), undefined);
  assert.equal(initialBrowserEntry({ "z.tex": "", "a.tex": "" }), "a.tex");
});

test("a unique sibling bibliography breaks ties between complete entry documents", () => {
  const document = "\\documentclass{article}\n\\begin{document}Text\\end{document}";
  const project = { "a.tex": document, "b.tex": document, "zeta.TEX": document };
  const tied = { ...project, "b.bbl": "" };
  assert.equal(initialBrowserEntry(tied), "b.tex");
  // Extension matching is case-insensitive. Directory and stem matching are exact.
  assert.equal(initialBrowserEntry({ ...project, "zeta.BBL": "" }), "zeta.TEX");
  assert.equal(initialBrowserEntry({ ...project, "Zeta.bbl": "" }), "a.tex");
  assert.equal(initialBrowserEntry({ ...project, "other/b.bbl": "" }), "a.tex");
  assert.equal(initialBrowserEntry({ ...tied, "zeta.bbl": "" }), "a.tex");
  assert.equal(initialBrowserEntry({ "a.tex": "", "z.tex": "", "z.bbl": "" }), "a.tex");
  assert.equal(initialBrowserEntry({ ...tied, "main.tex": "\\input{b}" }), "main.tex");
  assert.equal(initialBrowserEntry({ ...tied, "main.tex": document }), "main.tex");
  assert.equal(initialBrowserEntry({
    "root.tex": document, "other/a.tex": document, "other/a.bbl": ""
  }), "root.tex");
});

class ControlledWorker implements BrowserCompilerWorker {
  onmessage: BrowserCompilerWorker["onmessage"] = null;
  onerror: BrowserCompilerWorker["onerror"] = null;
  onmessageerror: BrowserCompilerWorker["onmessageerror"] = null;
  requests: BrowserCompileRequest[] = [];
  modules: WebAssembly.Module[] = [];
  terminated = false;
  postError: Error | null = null;

  postMessage(message: BrowserWorkerMessage, transfer: Transferable[]) {
    if (this.postError) throw this.postError;
    if (message.type === "initialize") {
      this.modules.push(message.module);
      return;
    }
    this.requests.push(structuredClone(message, { transfer }));
  }

  terminate() { this.terminated = true; }

  respond(response: BrowserCompileResponse) {
    this.onmessage?.({ data: response } as MessageEvent<BrowserCompileResponse>);
  }

  complete(revision: number, requestId = this.requests.at(-1)!.requestId) {
    const result = {
      extracted_text: `revision ${revision}`,
      build_metadata: { revision },
      pdf: new Uint8Array([37, 80, 68, 70])
    } as BrowserCompileResult;
    this.respond({ type: "compiled", requestId, revision, result });
  }
}

function setup(timeoutMs = 5_000, load = loadModule) {
  const workers: ControlledWorker[] = [];
  const client = new BrowserCompilerClient(() => {
    const worker = new ControlledWorker();
    workers.push(worker);
    return worker;
  }, load, timeoutMs);
  return { workers, client };
}

function build(revision: number, start: number): BrowserCompileResult {
  const pages = [start, 0].map((offset, i) => ({
    page_id: `paint-${i}`, content_hash: `hash-${i}`,
    width_pt: 100, height_pt: 150, ops: [],
    source_spans: [{ path: "source.tex", start_utf8: offset, end_utf8: offset + 4 }]
  }));
  return {
    schema_version: 1, extracted_text: "test", event_count: 2,
    diagnostics: [], pdf: new Uint8Array([37, 80, 68, 70]),
    build_metadata: {
      schema_version: 1, compile_mode: "one_shot", revision,
      pages: { total: 2, changed: 2, reused: 0, removed: 0 }, event_count: 2, diagnostic_count: 0
    },
    page_artifact: {
      schema_version: 2, revision, pages, fonts: [], assets: [],
      changed_page_ids: pages.map((p) => p.page_id), removed_page_ids: []
    }
  };
}

test("a single streamed gzip download serves concurrent requests and replacement workers", async (t) => {
  const fetch = t.mock.method(globalThis, "fetch", async () => new Response(gzipSync(emptyWasm)));
  const load = createModuleLoader("/test.gzip.bin", true);
  const first = load();
  assert.equal(load(), first);
  const code = await first;
  assert.ok(code instanceof WebAssembly.Module);
  assert.equal(await load(), code);
  assert.equal(fetch.mock.callCount(), 1);
});

test("HTTP, gzip and invalid module errors are retryable without retaining a rejected promise", async (t) => {
  const responses = [
    new Response("failed", { status: 503 }), new Response("not gzip"),
    new Response(gzipSync("not wasm")), new Response(gzipSync(emptyWasm)), new Response(emptyWasm)
  ];
  t.mock.method(globalThis, "fetch", async () => responses.shift()!);
  const load = createModuleLoader("compiler.gzip.bin", true);
  await assert.rejects(load(), /HTTP 503/);
  await assert.rejects(load());
  await assert.rejects(load(), WebAssembly.CompileError);
  assert.ok(await load() instanceof WebAssembly.Module);
  assert.ok(await createModuleLoader("compiler.wasm", false)() instanceof WebAssembly.Module);
  assert.equal(responses.length, 0);
});

test("only the current worker receives compiled code after a cancellation during startup", async () => {
  const { workers, client } = setup();
  const cancelled = assert.rejects(client.compileSource("first", 1), { name: "AbortError" });
  const second = client.compileSource("second", 2);
  await cancelled;
  assert.deepEqual(workers.map((w) => w.modules), [[], [module]]);
  workers[1].complete(2);
  await second;
  const third = client.compileSource("third", 3);
  await Promise.resolve();
  assert.equal(workers[1].modules.length, 1);
  workers[1].complete(3);
  await third;
  client.dispose();
});

test("module failures terminate only the affected worker and allow a clean retry", async () => {
  let attempts = 0;
  const { workers, client } = setup(5000, async () => {
    if (attempts++ === 0) throw new Error("WASI download failed");
    return module;
  });
  await assert.rejects(client.compileSource("first", 1), /WASI download failed/);
  assert.ok(workers[0].terminated);
  const second = client.compileSource("second", 2);
  await Promise.resolve();
  assert.deepEqual(workers[1].modules, [module]);
  workers[1].complete(2);
  await second;
  client.dispose();
});

test("immutable page reuse compares provenance and respects oversized fallback", async () => {
  const worker = new ControlledWorker();
  const client = new BrowserCompilerClient(() => worker, loadModule, 5000, true);
  async function compile(revision: number, start: number, large = false) {
    const pending = client.compileSource("input", revision);
    const { requestId, reuseImmutablePages } = worker.requests.at(-1)!;
    assert.equal(reuseImmutablePages, true);
    const result = build(revision, start);
    if (large) result.page_artifact.pages[0]!.source_spans.push("x".repeat(4 * 1024 * 1024));
    const encoded = encodePages(result);
    assert.equal(encoded === null, large);
    worker.respond(encoded
      ? { type: "encoded", requestId, revision, result: encoded }
      : { type: "compiled", requestId, revision, result });
    const actual = await pending;
    assert.deepEqual(actual, result);
    return actual.page_artifact.pages;
  }
  const first = await compile(1, 10);
  const shifted = await compile(2, 12);
  assert.notEqual(first[0], shifted[0]);
  assert.equal(first[1], shifted[1]);
  await compile(3, 12, true);
  const fresh = await compile(4, 12);
  assert.notEqual(fresh[1], shifted[1]);
  client.dispose();
});

test("corrupt encoded pages reject the request and terminate the worker", async () => {
  const worker = new ControlledWorker();
  const client = new BrowserCompilerClient(() => worker, loadModule, 5000, true);
  const pending = client.compileSource("input", 1);
  const encoded = encodePages(build(1, 10))!;
  encoded.page_artifact.pages[0] = "invalid";
  worker.respond({ type: "encoded", revision: 1, requestId: 1, result: encoded });
  await assert.rejects(pending, /invalid page data/);
  assert.equal(worker.terminated, true);
  client.dispose();
});

test("compiler sends an immutable transferable snapshot and preserves editor buffers", async () => {
  const { workers, client } = setup();
  const bytes = new Uint8Array([65, 66]);
  const pending = client.compileProject({ "main.tex": bytes }, "main.tex", 1);
  assert.equal(workers.length, 1);
  bytes[0] = 90;
  assert.deepEqual([...workers[0].requests[0].files["main.tex"]], [65, 66]);
  assert.deepEqual([...bytes], [90, 66]);
  assert.equal(workers[0].requests[0].reuseImmutablePages, false);
  workers[0].complete(1);
  assert.equal((await pending).extracted_text, "revision 1");
  client.dispose();
});

test("idle worker is reused without sharing a previous compilation result", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("first", 1);
  workers[0].complete(1);
  await first;
  const second = client.compileSource("second", 2);
  assert.equal(workers.length, 1);
  assert.equal(workers[0].requests.length, 2);
  workers[0].complete(2);
  assert.equal((await second).build_metadata.revision, 2);
  client.dispose();
});

test("superseding a compile during startup terminates it and rejects even queued stale responses", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("obsolete", 1);
  const rejected = assert.rejects(first, { name: "AbortError" });
  const staleHandler = workers[0].onmessage!;
  const second = client.compileSource("latest", 2);
  assert.equal(workers[0].terminated, true);
  assert.equal(workers.length, 2);
  await rejected;
  let settled = false;
  void second.then(() => { settled = true; });
  staleHandler({ data: {
    type: "failed", requestId: workers[1].requests[0].requestId, revision: 2,
    error: "late event from old worker"
  } } as MessageEvent<BrowserCompileResponse>);
  workers[1].complete(1, workers[0].requests[0].requestId);
  await Promise.resolve();
  assert.equal(settled, false);
  workers[1].complete(2);
  assert.equal((await second).build_metadata.revision, 2);
  client.dispose();
});

test("AbortSignal interrupts the worker and the next compile starts cleanly", async () => {
  const { workers, client } = setup();
  const controller = new AbortController();
  const first = client.compileSource("cancel", 1, { signal: controller.signal });
  const rejected = assert.rejects(first, { name: "AbortError" });
  controller.abort();
  await rejected;
  assert.equal(workers[0].terminated, true);
  const second = client.compileSource("recover", 2);
  workers[1].complete(2);
  await second;
  client.dispose();
});

test("an already aborted request does not replace an active request", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("active", 1);
  await assert.rejects(client.compileSource("cancelled", 2, {
    signal: AbortSignal.abort()
  }), { name: "AbortError" });
  assert.equal(workers.length, 1);
  assert.equal(workers[0].terminated, false);
  workers[0].complete(1);
  await first;
  client.dispose();
});

test("completed requests detach their abort handlers", async () => {
  const { workers, client } = setup();
  const controller = new AbortController();
  const first = client.compileSource("first", 1, { signal: controller.signal });
  workers[0].complete(1);
  await first;
  const second = client.compileSource("second", 2);
  controller.abort();
  assert.equal(workers[0].terminated, false);
  workers[0].complete(2);
  await second;
  client.dispose();
});

test("worker crash rejects the request and recovery creates a fresh worker", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("crash", 1);
  const rejected = assert.rejects(first, /worker crashed/);
  workers[0].onerror?.({ message: "worker crashed", preventDefault() {} } as ErrorEvent);
  await rejected;
  assert.equal(workers[0].terminated, true);
  const second = client.compileSource("recover", 2);
  workers[1].complete(2);
  await second;
  client.dispose();
});

test("TeX errors keep the worker while fatal and decoding failures replace it", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("bad input", 1);
  workers[0].respond({ type: "failed", requestId: 1, revision: 1, error: "TeX error" });
  await assert.rejects(first, /TeX error/);
  assert.equal(workers[0].terminated, false);
  const second = client.compileSource("fixed input", 2);
  workers[0].complete(2);
  assert.equal((await second).build_metadata.revision, 2);
  const third = client.compileSource("trap", 3);
  workers[0].respond({
    type: "failed", requestId: 3, revision: 3, error: "unreachable", fatal: true
  });
  await assert.rejects(third, /unreachable/);
  assert.equal(workers[0].terminated, true);
  const fourth = client.compileSource("bad response", 4);
  workers[1].onmessageerror?.({} as MessageEvent);
  await assert.rejects(fourth, /could not be decoded/);
  const fifth = client.compileSource("recovered", 5);
  workers[2].complete(5);
  await fifth;
  client.dispose();
});

test("the worker reports failures outside the compiler as fatal", async (t) => {
  const scope = globalThis as unknown as {
    onmessage?: (event: { data: BrowserWorkerMessage }) => Promise<void>;
    postMessage?: (message: BrowserCompileResponse) => void;
  };
  const messages: BrowserCompileResponse[] = [];
  scope.postMessage = (message) => { messages.push(message); };
  t.after(() => { delete scope.onmessage; delete scope.postMessage; });
  await import("../src/lib/browser-compiler.worker.ts");
  await scope.onmessage!({ data: { type: "initialize", module } });
  // The empty module has no entry point, so this fails before any TeX runs.
  await scope.onmessage!({ data: {
    type: "compile", requestId: 7, revision: 3, entry: "main.tex", files: {}
  } });
  assert.equal(messages.length, 1);
  const [{ error, ...failure }] = messages as Array<{ error: string } & object>;
  assert.deepEqual(failure, { type: "failed", requestId: 7, revision: 3, fatal: true });
  assert.ok(error);
});

test("edits during a short build wait for its worker and submit only the newest", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { workers, client } = setup();
  const text = (index: number) => (
    new TextDecoder().decode(workers[0].requests[index].files["main.tex"])
  );
  const builds = [client.compileSource("one", 1)];
  await setImmediate();
  t.mock.timers.tick(100);
  builds.push(client.compileSource("two", 2), client.compileSource("three", 3));
  for (const build of builds.slice(0, 2)) await assert.rejects(build, { name: "AbortError" });
  assert.equal(workers[0].requests.length, 1);
  // Neither the late result nor a late TeX error may settle the newest request.
  workers[0].complete(1);
  assert.deepEqual([workers[0].requests.length, text(1)], [2, "three"]);
  const newest = client.compileSource("four", 4);
  await assert.rejects(builds[2], { name: "AbortError" });
  workers[0].respond({ type: "failed", requestId: 3, revision: 3, error: "obsolete" });
  assert.deepEqual([workers[0].requests.length, text(2)], [3, "four"]);
  t.mock.timers.tick(299);
  workers[0].complete(4);
  assert.equal((await newest).build_metadata.revision, 4);
  assert.deepEqual([workers.length, workers[0].terminated], [1, false]);
  client.dispose();
});

test("a superseded build is stopped once its total time reaches the limit", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { workers, client } = setup();
  const first = client.compileSource("long", 1);
  await setImmediate();
  t.mock.timers.tick(200);
  const second = client.compileSource("newest", 2);
  await assert.rejects(first, { name: "AbortError" });
  const late = workers[0].onmessage!;
  t.mock.timers.tick(99);
  assert.deepEqual([workers.length, workers[0].terminated], [1, false]);
  t.mock.timers.tick(1);
  assert.deepEqual([workers.length, workers[0].terminated], [2, true]);
  assert.equal(workers[1].requests[0].revision, 2);
  late({ data: {
    type: "failed", requestId: 2, revision: 2, error: "late event from old worker"
  } } as MessageEvent<BrowserCompileResponse>);
  await setImmediate();
  // The replacement has now run past the limit as well.
  t.mock.timers.tick(300);
  const third = client.compileSource("third", 3);
  await assert.rejects(second, { name: "AbortError" });
  assert.deepEqual([workers.length, workers[1].terminated], [3, true]);
  workers[2].complete(3);
  assert.equal((await third).build_metadata.revision, 3);
  client.dispose();
});

test("while builds run long, an edit does not wait for the previous one", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { workers, client } = setup();
  const long = client.compileSource("long", 1);
  await setImmediate();
  t.mock.timers.tick(1_000);
  workers[0].complete(1);
  await long;
  const second = client.compileSource("second", 2);
  t.mock.timers.tick(10);
  const third = client.compileSource("third", 3);
  await assert.rejects(second, { name: "AbortError" });
  assert.deepEqual([workers.length, workers[0].terminated], [2, true]);
  await setImmediate();
  t.mock.timers.tick(10);
  workers[1].complete(3);
  await third;
  const fourth = client.compileSource("fourth", 4);
  client.supersede();
  await assert.rejects(fourth, { name: "AbortError" });
  assert.equal(workers[1].terminated, false);
  client.dispose();
});

test("superseding without a new request still stops a long build", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { workers, client } = setup();
  const first = client.compileSource("undone", 1);
  await setImmediate();
  client.supersede();
  await assert.rejects(first, { name: "AbortError" });
  t.mock.timers.tick(300);
  assert.deepEqual([workers.length, workers[0].terminated], [1, true]);
  const second = client.compileSource("next", 2);
  workers[1].complete(2);
  await second;
  client.dispose();
});

test("a crash in a superseded build restarts the waiting request", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("crash", 1);
  await setImmediate();
  const second = client.compileSource("waiting", 2);
  await assert.rejects(first, { name: "AbortError" });
  workers[0].onerror?.({ message: "worker crashed", preventDefault() {} } as ErrorEvent);
  assert.equal(workers[0].terminated, true);
  workers[1].complete(2);
  assert.equal((await second).build_metadata.revision, 2);
  client.dispose();
});

test("aborting a waiting request leaves nothing to run", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("first", 1);
  await setImmediate();
  const controller = new AbortController();
  const waiting = client.compileSource("waiting", 2, { signal: controller.signal });
  await assert.rejects(first, { name: "AbortError" });
  controller.abort();
  await assert.rejects(waiting, { name: "AbortError" });
  assert.equal(workers[0].terminated, true);
  const next = client.compileSource("next", 3);
  assert.deepEqual(workers[1].requests.map((request) => request.revision), [3]);
  workers[1].complete(3);
  await next;
  client.dispose();
});

test("response envelope and artifact revision must agree with the pending request", async () => {
  const { workers, client } = setup();
  const first = client.compileSource("expected 1", 1);
  workers[0].complete(2);
  await assert.rejects(first, /different revision/);
  const second = client.compileSource("expected 2", 2);
  workers[1].respond({
    type: "compiled", requestId: 2, revision: 2,
    result: { build_metadata: { revision: 1 } } as BrowserCompileResult
  });
  await assert.rejects(second, /invalid build metadata/);
  client.dispose();
});

test("hung workers time out, terminate, and allow another build", async () => {
  const { workers, client } = setup(10);
  await assert.rejects(client.compileSource("hang", 1), /timed out/);
  assert.equal(workers[0].terminated, true);
  const next = client.compileSource("recover", 2);
  workers[1].complete(2);
  await next;
  client.dispose();
});

test("dispose terminates pending and idle workers and prohibits subsequent use", async () => {
  const { workers, client } = setup();
  const pending = client.compileSource("running", 1);
  client.dispose();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(workers[0].terminated, true);
  await assert.rejects(client.compileSource("after dispose", 2), /disposed/);
  assert.equal(workers.length, 1);
  client.dispose();
});

test("worker startup failures reject asynchronously and can be retried", async () => {
  const worker = new ControlledWorker();
  let attempts = 0;
  const client = new BrowserCompilerClient(() => {
    if (attempts++ === 0) throw new Error("Worker startup failed");
    return worker;
  }, loadModule);
  await assert.rejects(client.compileSource("first", 1), /startup failed/);
  const second = client.compileSource("second", 2);
  worker.complete(2);
  await second;
  client.dispose();
});
