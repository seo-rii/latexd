import test from "node:test";
import assert from "node:assert/strict";
import { readable } from "svelte/store";

import { mountLatexdViewerHost } from "../src/lib/viewer-host.ts";

async function withViewerBrowserHarness(optionsOrRun, maybeRun) {
  const options = typeof optionsOrRun === "function" ? {} : (optionsOrRun ?? {});
  const run = typeof optionsOrRun === "function" ? optionsOrRun : maybeRun;
  const previousWindow = globalThis.window;
  const previousDocument = globalThis.document;
  const previousFetch = globalThis.fetch;
  const previousWebSocket = globalThis.WebSocket;
  const previousCustomEvent = globalThis.CustomEvent;

  class FakeNode extends EventTarget {
    constructor(tagName) {
      super();
      this.tagName = String(tagName || "div").toUpperCase();
      this.children = [];
      this.parentNode = null;
      this.className = "";
      this.dataset = {};
      this.style = {};
      this.hidden = false;
      this.disabled = false;
      this.href = "";
      this.src = "";
      this.type = "";
      this.alt = "";
      this.textContent = "";
      this.scrollTop = 0;
      this.naturalWidth = 0;
      this.naturalHeight = 0;
      this._innerHTML = "";
    }

    append(...children) {
      this.appendChild(...children);
    }

    appendChild(...children) {
      for (const child of children) {
        if (!child) {
          continue;
        }
        if (child.tagName === "#FRAGMENT") {
          this.appendChild(...child.children);
          continue;
        }
        child.parentNode = this;
        this.children.push(child);
      }
      return children[children.length - 1] ?? null;
    }

    before(...nodes) {
      for (const node of nodes) {
        const parent = node.parentNode;
        if (parent) {
          parent.children = parent.children.filter((child) => child !== node);
        }
        node.parentNode = this.parentNode;
      }
      const siblings = this.parentNode.children;
      siblings.splice(siblings.indexOf(this), 0, ...nodes);
    }

    getContext() {
      return { transferFromImageBitmap: (bitmap) => { this.picture = bitmap; } };
    }

    replaceChildren(...children) {
      this.children = [];
      this.appendChild(...children);
    }

    setAttribute(name, value) {
      this[name] = String(value);
    }

    removeAttribute(name) {
      delete this[name];
    }

    scrollIntoView() {}

    getBoundingClientRect() {
      return {
        left: 0,
        top: 0,
        right: 612,
        bottom: 792,
        width: 612,
        height: 792
      };
    }

    querySelector(selector) {
      const wanted = selector.startsWith(".") ? selector.slice(1) : null;
      const queue = [...this.children];
      while (queue.length > 0) {
        const node = queue.shift();
        if (
          wanted
          && String(node.className).split(/\s+/).includes(wanted)
        ) {
          return node;
        }
        queue.push(...node.children);
      }
      return null;
    }

    set innerHTML(html) {
      this._innerHTML = html;
      this.children = [];
      if (html.includes("page-card__meta")) {
        const meta = new FakeNode("div");
        meta.className = "page-card__meta";
        const label = new FakeNode("span");
        label.className = "page-card__label";
        const id = new FakeNode("span");
        id.className = "page-card__id";
        meta.append(label, id);

        const stage = new FakeNode("div");
        stage.className = "page-stage";
        stage.hidden = true;
        const image = new FakeNode("img");
        image.className = "page-image";
        const tiles = new FakeNode("div");
        tiles.className = "page-tiles";
        const selected = new FakeNode("div");
        selected.className = "page-sync-marker page-sync-marker--selected";
        selected.hidden = true;
        const hovered = new FakeNode("div");
        hovered.className = "page-sync-marker page-sync-marker--hover";
        hovered.hidden = true;
        stage.append(image, tiles, selected, hovered);

        const frame = new FakeNode("iframe");
        frame.className = "page-frame";
        this.append(meta, stage, frame);
        return;
      }
      if (html.includes("source-line__number")) {
        const number = new FakeNode("span");
        number.className = "source-line__number";
        const text = new FakeNode("span");
        text.className = "source-line__text";
        this.append(number, text);
      }
    }

    get innerHTML() {
      return this._innerHTML;
    }
  }

  class FakeCustomEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      this.detail = init.detail;
    }
  }

  const elementIds = [
    "revision",
    "build-status",
    "changed-files",
    "diagnostics",
    "source-status",
    "source-file",
    "source-selection",
    "source-viewer",
    "source-open",
    "source-link",
    "page-label",
    "zoom-label",
    "frame",
    "placeholder",
    "preview",
    "preview-stack",
    "prev-page",
    "next-page",
    "zoom-out",
    "zoom-in"
  ];
  const elements = new Map(elementIds.map((id) => [id, new FakeNode("div")]));
  const frame = elements.get("frame");
  frame.scrollTop = 0;
  const fakeShadowRoot = new FakeNode("#shadow-root");
  fakeShadowRoot.querySelector = (selector) => {
    if (selector.startsWith("#")) {
      return elements.get(selector.slice(1)) ?? null;
    }
    return null;
  };
  const fakeRoot = new FakeNode("div");
  fakeRoot.attachShadow = () => {
    fakeRoot.shadowRoot = fakeShadowRoot;
    return fakeShadowRoot;
  };
  fakeRoot.shadowRoot = null;
  const fakeDocument = {
    createElement(tagName) {
      return new FakeNode(tagName);
    },
    createDocumentFragment() {
      return new FakeNode("#fragment");
    }
  };

  const fetchCalls = [];
  const sockets = [];
  let nextAnimationFrameHandle = 1;
  const pendingAnimationFrames = new Map();
  const fakeWindow = new EventTarget();
  fakeWindow.location = new URL("http://example.test/");
  if (typeof options.initialHash === "string" && options.initialHash.length > 0) {
    fakeWindow.location.hash = options.initialHash.startsWith("#")
      ? options.initialHash
      : `#${options.initialHash}`;
  }
  fakeWindow.history = {
    replaceState(_state, _title, nextUrl) {
      fakeWindow.location = new URL(String(nextUrl), fakeWindow.location.href);
    }
  };
  fakeWindow.requestAnimationFrame = (callback) => {
    const handle = nextAnimationFrameHandle;
    nextAnimationFrameHandle += 1;
    if (options.driveAnimationFrames) {
      pendingAnimationFrames.set(handle, callback);
    }
    return handle;
  };
  fakeWindow.cancelAnimationFrame = (handle) => {
    pendingAnimationFrames.delete(handle);
  };

  const jsonResponse = (body, status = 200) => ({
    ok: status >= 200 && status < 300,
    status,
    async json() {
      return JSON.parse(JSON.stringify(body));
    }
  });

  const jumpPayload = {
    rev: 15,
    file: "main.tex",
    absolute_file: "/tmp/project/main.tex",
    file_uri: "file:///tmp/project/main.tex",
    editor_uri: "",
    editor_preview_kind: "none",
    offset_utf8: 8,
    line: 2,
    line0: 1,
    column: 4,
    column0: 3,
    source_hash: "#src=main.tex&line=2&column=4",
    editor_cwd: "/tmp/project",
    editor_launch_supported: false,
    editor_program: "",
    editor_args: [],
    editor_command_line: "",
    page_id: "page-a",
    page_index: 0,
    page_width_px: 612,
    page_height_px: 792,
    page_source_start_utf8: 5,
    page_source_end_utf8: 20,
    page_output_start_utf8: 32,
    page_output_end_utf8: 64,
    item: {
      file: "main.tex",
      start_utf8: 8,
      end_utf8: 14,
      output_start_utf8: 40,
      output_end_utf8: 56,
      start_line: 2,
      end_line: 3,
      left_px: 72,
      right_px: 180,
      top_px: 100,
      bottom_px: 220
    }
  };

  const fakeFetch = async (input, init = {}) => {
    const url = new URL(typeof input === "string" ? input : String(input), fakeWindow.location.href);
    fetchCalls.push({
      url: url.toString(),
      method: init.method ?? "GET",
      body: init.body ?? null
    });
    if (url.pathname === "/api/state") {
      const stateResponse = options.stateResponsePromise
        ? await options.stateResponsePromise
        : options.stateResponse;
      return jsonResponse({
        current_rev: 15,
        last_applied_rev: 15,
        pdf_url: "/artifacts/rev/15/main.pdf",
        page_ids: ["page-a"],
        page_artifacts: [
          {
            page_id: "page-a",
            pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
            svg_url: "/artifacts/rev/15/pages/page-a.svg"
          }
        ],
        diagnostics: [],
        changed_files: [],
        building: false,
        last_build_succeeded: true,
        editor_bridge_enabled: false,
        ...(stateResponse ?? {})
      });
    }
    if (url.pathname === "/api/source-file/15") {
      return jsonResponse({
        rev: 15,
        file: "main.tex",
        content: "lead\nbody\ntail\n",
        line_count: 3
      });
    }
    if (url.pathname === "/api/syncmap/15/page-a") {
      return jsonResponse({
        rev: 15,
        page_id: "page-a",
        page_width_px: 612,
        page_height_px: 792,
        page_source_start_utf8: 5,
        page_source_end_utf8: 20,
        page_output_start_utf8: 32,
        page_output_end_utf8: 64,
        items: [jumpPayload.item]
      });
    }
    if (url.pathname === "/api/tiles/15/page-a") {
      if (typeof options.tileManifestResponse === "function") {
        return jsonResponse(options.tileManifestResponse(url));
      }
      return jsonResponse({
        rev: 15,
        page_id: "page-a",
        tile_size: Number(url.searchParams.get("tile_size") ?? 256),
        items: []
      });
    }
    if (url.pathname === "/api/source-jump/15") {
      if (typeof options.sourceJumpStatus === "number") {
        return jsonResponse({ error: "source jump failed" }, options.sourceJumpStatus);
      }
      return jsonResponse({
        ...jumpPayload,
        ...(options.sourceJumpResponse ?? {})
      });
    }
    if (url.pathname === "/api/open-source/15") {
      if (typeof options.openSourceStatus === "number") {
        return jsonResponse({ error: "open source failed" }, options.openSourceStatus);
      }
      return jsonResponse({
        ...jumpPayload,
        launched: false
      });
    }
    throw new Error(`unexpected fetch: ${url}`);
  };

  class FakeWebSocket extends EventTarget {
    static OPEN = 1;

    constructor() {
      super();
      this.readyState = 0;
      sockets.push(this);
    }

    send() {}

    close() {}
  }

  const flush = async () => {
    await Promise.resolve();
    if (options.driveAnimationFrames) {
      while (pendingAnimationFrames.size > 0) {
        const callbacks = [...pendingAnimationFrames.values()];
        pendingAnimationFrames.clear();
        for (const callback of callbacks) {
          callback(0);
        }
        await Promise.resolve();
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 0));
    await Promise.resolve();
  };

  const mountTestHost = () => {
    return mountLatexdViewerHost(fakeRoot, {
      window: fakeWindow,
      document: fakeDocument,
      fetch: fakeFetch,
      WebSocket: FakeWebSocket,
      CustomEvent: FakeCustomEvent,
      ...(options.hostOptions ?? {})
    });
  };

  let mountedViewer = null;
  try {
    mountedViewer = mountTestHost();
    await flush();
    return await run({
      window: fakeWindow,
      fetchCalls,
      flush,
      sockets,
      elements,
      viewer: mountedViewer
    });
  } finally {
    mountedViewer?.destroy();
    globalThis.window = previousWindow;
    globalThis.document = previousDocument;
    globalThis.fetch = previousFetch;
    globalThis.WebSocket = previousWebSocket;
    globalThis.CustomEvent = previousCustomEvent;
  }
}

test("atomic preview base mismatch reloads state and preserves the old preview until resolution", async () => {
  const options: any = {
    stateResponse: {
      preview_protocol_version: 1,
      source_snapshot: [{ file: "main.tex", content: "source 15", line_count: 1 }]
    }
  };
  await withViewerBrowserHarness(options, async ({ viewer, sockets, flush, fetchCalls }) => {
    const original = viewer.getState();
    let resolveState;
    options.stateResponsePromise = new Promise((resolve) => { resolveState = resolve; });
    sockets[0].dispatchEvent(new MessageEvent("message", { data: JSON.stringify({
      type: "preview_committed", base_preview_rev: 16, new_preview_rev: 17,
      pdf_url: "/artifacts/rev/17/main.pdf", page_ids: ["page-b"],
      page_artifacts: [{ page_id: "page-b", pdf_url: "/artifacts/rev/17/pages/page-b.pdf" }],
      source_snapshot: [{ file: "main.tex", content: "source 17", line_count: 1 }], ops: []
    }) }));
    await flush();
    assert.equal(fetchCalls.filter((call) => call.url.endsWith("/api/state")).length, 2);
    assert.equal(viewer.getState().lastAppliedRev, 15);
    assert.strictEqual(viewer.getState().pages, original.pages);
    assert.strictEqual(viewer.getState().sourceFiles, original.sourceFiles);
    resolveState({
      preview_protocol_version: 1, current_rev: 18, last_applied_rev: 17,
      pdf_url: "/artifacts/rev/17/main.pdf", page_ids: ["page-b"],
      page_artifacts: [{ page_id: "page-b", pdf_url: "/artifacts/rev/17/pages/page-b.pdf" }],
      source_snapshot: [{ file: "main.tex", content: "source 17", line_count: 1 }],
      building: false, last_build_succeeded: false
    });
    await flush();
    assert.equal(viewer.getState().lastAppliedRev, 17);
    assert.equal(viewer.getState().currentRev, 18);
    assert.equal(viewer.getState().previewResyncRev, 0);
    assert.deepEqual(viewer.getState().pageIds, ["page-b"]);
    assert.equal(viewer.getState().sourceFiles["main.tex"].content, "source 17");
  });
});

test("socket reconnection reloads the latest preview without waiting for another build", async () => {
  const options: any = { stateResponse: { preview_protocol_version: 1 } };
  await withViewerBrowserHarness(options, async ({ viewer, sockets, flush, fetchCalls }) => {
    assert.equal(viewer.getState().lastAppliedRev, 15);
    options.stateResponse = {
      preview_protocol_version: 1, current_rev: 16, last_applied_rev: 16,
      source_snapshot: [{ file: "main.tex", content: "reconnected source", line_count: 1 }]
    };
    sockets[0].readyState = 1;
    sockets[0].dispatchEvent(new Event("open"));
    await flush();
    assert.equal(fetchCalls.filter((call) => call.url.endsWith("/api/state")).length, 2);
    assert.equal(viewer.getState().lastAppliedRev, 16);
    assert.equal(viewer.getState().sourceFiles["main.tex"].content, "reconnected source");
  });
});

test("viewer leases the applied preview, replaces it on commit, and releases on destroy", async () => {
  await withViewerBrowserHarness({ stateResponse: { preview_protocol_version: 1 } }, async ({ viewer, sockets, flush }) => {
    const frames = [];
    sockets[0].send = (payload) => frames.push(JSON.parse(payload));
    sockets[0].readyState = 1;
    sockets[0].dispatchEvent(new Event("open"));
    await flush();
    assert.deepEqual(frames.filter((frame) => frame.type === "preview_lease"), [{ type: "preview_lease", rev: 15 }]);
    sockets[0].dispatchEvent(new MessageEvent("message", { data: JSON.stringify({
      type: "build_started", rev: 16, changed_files: ["main.tex"]
    }) }));
    assert.equal(frames.filter((frame) => frame.type === "preview_lease").length, 1, "build notices do not release last-good preview");
    sockets[0].dispatchEvent(new MessageEvent("message", { data: JSON.stringify({
      type: "preview_committed", base_preview_rev: 15, new_preview_rev: 16,
      pdf_url: "/artifacts/rev/16/main.pdf", page_ids: [], page_artifacts: [],
      source_snapshot: [], ops: []
    }) }));
    assert.equal(viewer.getState().lastAppliedRev, 16);
    assert.deepEqual(frames.filter((frame) => frame.type === "preview_lease").at(-1), { type: "preview_lease", rev: 16 });
    viewer.destroy();
    assert.deepEqual(frames.at(-1), { type: "preview_lease", rev: 0 });
  });
});

function installScrollablePreviewGeometry(elements, options = {}) {
  const frame = elements.get("frame");
  const previewStack = elements.get("preview-stack");
  assert.ok(frame);
  assert.ok(previewStack);

  const frameTop = options.frameTop ?? 0;
  const frameHeight = options.frameHeight ?? 600;
  const frameWidth = options.frameWidth ?? 612;
  const pageHeight = options.pageHeight ?? 800;
  const pageGap = options.pageGap ?? 40;

  frame.getBoundingClientRect = () => ({
    left: 0,
    top: frameTop,
    right: frameWidth,
    bottom: frameTop + frameHeight,
    width: frameWidth,
    height: frameHeight
  });
  frame.scrollTo = ({ top } = {}) => {
    if (typeof top === "number" && Number.isFinite(top)) {
      frame.scrollTop = Math.max(0, top);
    }
  };

  for (const [index, pageNode] of previewStack.children.entries()) {
    const absoluteTop = index * (pageHeight + pageGap);
    const getRect = () => {
      const top = frameTop + absoluteTop - frame.scrollTop;
      return {
        left: 0,
        top,
        right: frameWidth,
        bottom: top + pageHeight,
        width: frameWidth,
        height: pageHeight
      };
    };
    pageNode.getBoundingClientRect = getRect;
    const stage = pageNode.querySelector(".page-stage");
    if (stage) {
      stage.getBoundingClientRect = getRect;
    }
  }

  return {
    frame,
    pageHeight,
    pageGap
  };
}

test("viewer open-source without editor bridge still fetches resolved payload", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdOpenSelectedSource();
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.equal(openSourceCall.method, "POST");
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, true);
    assert.equal(detail.previewOnly, false);
    assert.equal(detail.launched, false);
    assert.equal(detail.absoluteFile, "/tmp/project/main.tex");
    assert.equal(detail.fileUri, "file:///tmp/project/main.tex");
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.item?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.editorPreviewKind, "none");
    assert.equal(detail.editorLaunchSupported, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].launchRequested, true);
    assert.equal(resolvedEvents[0].launched, false);
  });
});

test("viewer host forwards state changes through the app callback", async () => {
  const seenEvents = [];
  await withViewerBrowserHarness({
    hostOptions: {
      onEvent(event) {
        seenEvents.push(event.type);
      }
    }
  }, async ({ flush }) => {
    await flush();
    assert.deepEqual(seenEvents, ["state-changed"]);
  });
});

test("viewer host can mount against an app-owned realtime socket", async () => {
  let openCalls = 0;
  let socketCloseCalls = 0;
  let realtimeDestroyCalls = 0;
  const socket = new EventTarget();
  socket.readyState = 0;
  socket.send = () => {};
  socket.close = () => {
    socketCloseCalls += 1;
  };

  await withViewerBrowserHarness({
    hostOptions: {
      realtime: {
        openWebSocket() {
          openCalls += 1;
          return socket;
        },
        status: readable({
          phase: "open",
          url: "ws://example.test/ws"
        }),
        messages: readable(null),
        destroy() {
          realtimeDestroyCalls += 1;
        }
      }
    }
  }, async ({ flush }) => {
    socket.readyState = 1;
    socket.dispatchEvent(new Event("open"));
    await flush();
    assert.equal(openCalls, 1);
  });

  assert.equal(socketCloseCalls, 0);
  assert.equal(realtimeDestroyCalls, 0);
});

test("viewer reconnects after the preview socket closes", async () => {
  await withViewerBrowserHarness(async ({ sockets, flush }) => {
    assert.equal(sockets.length, 1);
    sockets[0].readyState = 3;
    sockets[0].dispatchEvent(new Event("close"));

    await new Promise((resolve) => setTimeout(resolve, 300));
    await flush();

    assert.equal(sockets.length, 2);
  });
});

test("viewer ignores malformed websocket frames", async () => {
  await withViewerBrowserHarness(async ({ sockets, viewer, flush }) => {
    const initialRev = viewer.getState().currentRev;

    sockets[0].dispatchEvent(new MessageEvent("message", { data: "not-json" }));
    sockets[0].dispatchEvent(new MessageEvent("message", { data: new Blob(["binary"]) }));
    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({ type: "patch_pages", rev: 16, ops: null })
    }));
    await flush();

    assert.equal(viewer.getState().currentRev, 16);
    assert.deepEqual(viewer.getState().pendingPagePatchOps, []);
    assert.ok(viewer.getState().currentRev >= initialRev);
  });
});

test("stale initial state cannot overwrite a newer websocket revision", async () => {
  let resolveState;
  const stateResponsePromise = new Promise((resolve) => {
    resolveState = resolve;
  });
  await withViewerBrowserHarness({ stateResponsePromise }, async ({ sockets, viewer, flush }) => {
    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready",
        rev: 16,
        pdf_url: "/artifacts/rev/16/main.pdf",
        page_ids: ["page-new"],
        page_artifacts: [{
          page_id: "page-new",
          pdf_url: "/artifacts/rev/16/pages/page-new.pdf",
          svg_url: "/artifacts/rev/16/pages/page-new.svg"
        }]
      })
    }));
    await flush();
    resolveState({});
    await flush();

    assert.equal(viewer.getState().currentRev, 16);
    assert.deepEqual(viewer.getState().pageIds, ["page-new"]);
  });
});

test("a logical page move preserves its local viewport offset even when paint IDs stay in order", async () => {
  const page_ids = ["a", "b", "c"];
  const page_artifacts = page_ids.map((page_id) => ({ page_id, pdf_url: "/same.pdf" }));
  const anchor = { labels: ["selected"], sources: [] };
  await withViewerBrowserHarness({
    stateResponse: {
      preview_protocol_version: 1, page_ids, page_artifacts, page_anchors: { b: anchor }
    }
  }, async ({ elements, sockets, viewer, flush }) => {
    const { frame, pageHeight, pageGap } = installScrollablePreviewGeometry(elements, { frameTop: 50 });
    frame.scrollTop = pageHeight + pageGap + 120;
    frame.dispatchEvent(new Event("scroll"));
    await flush();
    assert.equal(viewer.getState().currentPage, 2);
    assert.equal(frame.scrollTop, pageHeight + pageGap + 120);

    sockets[0].dispatchEvent(new MessageEvent("message", { data: JSON.stringify({
      type: "preview_committed", base_preview_rev: 15, new_preview_rev: 16,
      pdf_url: "/artifacts/rev/16/main.pdf", page_ids, page_artifacts,
      page_anchors: { c: anchor }, source_snapshot: [], ops: []
    }) }));
    await flush();
    assert.equal(viewer.getState().currentPage, 3);
    assert.equal(frame.scrollTop, 2 * (pageHeight + pageGap) + 120);
    assert.equal(viewer.getState().scrollTop, frame.scrollTop);
  });
});

test("loading the actual SVG height above the selected page preserves the reading offset", async () => {
  const page_ids = ["a", "b"];
  await withViewerBrowserHarness({
    stateResponse: {
      page_ids,
      page_artifacts: page_ids.map((page_id) => ({
        page_id, pdf_url: `/${page_id}.pdf`, svg_url: `/${page_id}.svg`
      }))
    }
  }, async ({ elements, viewer, flush }) => {
    const { frame, pageGap } = installScrollablePreviewGeometry(elements, { pageHeight: 792 });
    const [first, second] = elements.get("preview-stack").children;
    const height = () => parseInt(first.querySelector(".page-stage").style.height, 10);
    const rect = second.getBoundingClientRect;
    second.getBoundingClientRect = () => {
      const top = height() + pageGap - frame.scrollTop;
      return { ...rect(), top, bottom: top + 792 };
    };
    frame.scrollTop = height() + pageGap + 120;
    frame.dispatchEvent(new Event("scroll"));
    await flush();
    assert.equal(viewer.getState().currentPage, 2);
    const image = first.querySelector(".page-image");
    image.naturalWidth = 793;
    image.naturalHeight = 1123;
    image.dispatchEvent(new Event("load"));
    await flush();
    assert.equal(height(), 1123);
    assert.equal(second.getBoundingClientRect().top, -120);
    assert.equal(viewer.getState().scrollTop, frame.scrollTop);
  });
});

test("viewer next and prev buttons scroll the frame to the active page", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      page_ids: ["page-a", "page-b", "page-c"],
      page_artifacts: [
        {
          page_id: "page-a",
          pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
          svg_url: "/artifacts/rev/15/pages/page-a.svg"
        },
        {
          page_id: "page-b",
          pdf_url: "/artifacts/rev/15/pages/page-b.pdf",
          svg_url: "/artifacts/rev/15/pages/page-b.svg"
        },
        {
          page_id: "page-c",
          pdf_url: "/artifacts/rev/15/pages/page-c.pdf",
          svg_url: "/artifacts/rev/15/pages/page-c.svg"
        }
      ]
    }
  }, async ({ elements, flush }) => {
    const { frame, pageHeight, pageGap } = installScrollablePreviewGeometry(elements);

    assert.equal(elements.get("page-label")?.textContent, "1 / 3");

    elements.get("next-page")?.dispatchEvent(new Event("click"));
    await flush();

    assert.equal(elements.get("page-label")?.textContent, "2 / 3");
    assert.equal(frame.scrollTop, pageHeight + pageGap);

    elements.get("prev-page")?.dispatchEvent(new Event("click"));
    await flush();

    assert.equal(elements.get("page-label")?.textContent, "1 / 3");
    assert.equal(frame.scrollTop, 0);
  });
});

test("viewer frame scrolling updates the active page label", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      page_ids: ["page-a", "page-b", "page-c"],
      page_artifacts: [
        {
          page_id: "page-a",
          pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
          svg_url: "/artifacts/rev/15/pages/page-a.svg"
        },
        {
          page_id: "page-b",
          pdf_url: "/artifacts/rev/15/pages/page-b.pdf",
          svg_url: "/artifacts/rev/15/pages/page-b.svg"
        },
        {
          page_id: "page-c",
          pdf_url: "/artifacts/rev/15/pages/page-c.pdf",
          svg_url: "/artifacts/rev/15/pages/page-c.svg"
        }
      ]
    }
  }, async ({ elements, flush }) => {
    const { frame, pageHeight, pageGap } = installScrollablePreviewGeometry(elements);

    frame.scrollTop = pageHeight + pageGap + 120;
    elements.get("frame")?.dispatchEvent(new Event("scroll"));
    await flush();
    assert.equal(elements.get("page-label")?.textContent, "2 / 3");

    frame.scrollTop = (pageHeight + pageGap) * 2 + 120;
    elements.get("frame")?.dispatchEvent(new Event("scroll"));
    await flush();
    assert.equal(elements.get("page-label")?.textContent, "3 / 3");
  });
});

test("viewer hover over the same preview item does not re-emit app events", async () => {
  const seenEvents = [];
  await withViewerBrowserHarness({
    hostOptions: {
      onEvent(event) {
        seenEvents.push(event.type);
      }
    }
  }, async ({ elements, flush }) => {
    seenEvents.length = 0;
    const stage = elements.get("preview-stack")?.children[0]?.querySelector(".page-stage");
    assert.ok(stage);

    const moveWithinFirstSyncItem = (x, y) => {
      const event = new Event("mousemove");
      Object.defineProperties(event, {
        clientX: { value: x },
        clientY: { value: y }
      });
      return event;
    };

    stage.dispatchEvent(moveWithinFirstSyncItem(96, 36));
    await flush();
    const afterFirstHover = seenEvents.slice();
    assert.deepEqual(afterFirstHover, ["source-hovered", "state-changed"]);

    stage.dispatchEvent(moveWithinFirstSyncItem(108, 44));
    await flush();
    assert.deepEqual(seenEvents, afterFirstHover);
  });
});

test("viewer open-source accepts canonical source hash direct input", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const detail = await window.latexdOpenSelectedSource("#src=main.tex&line=2&column=4");
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.equal(openSourceCall.method, "POST");
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.line, 2);
    assert.equal(detail.column, 4);
  });
});
test("viewer preview selected source without editor bridge keeps preview flags", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdPreviewSelectedSource();
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.equal(openSourceCall.method, "POST");
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.editorPreviewKind, "none");
    assert.equal(detail.editorLaunchSupported, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
    assert.equal(resolvedEvents[0].launched, false);
  });
});

test("viewer open-source accepts canonical source hash input without prior selection", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource("#src=main.tex&line=2&column=4");
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, true);
    assert.equal(detail.previewOnly, false);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer open-source direct object input prefers source hash over inconsistent explicit fields", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const detail = await window.latexdOpenSelectedSource({
      file: "wrong.tex",
      line: 9,
      column: 1,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.line, 2);
    assert.equal(detail.column, 4);
  });
});

test("viewer open-source accepts combined direct input object with launch false", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer open-source accepts direct canonical input plus launch false options", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource(
      "#src=main.tex&line=2&column=4",
      { launch: false }
    );
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer open-source legacy launch-only object still previews selected source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdOpenSelectedSource({ launch: false });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.source?.file, "main.tex");
    assert.equal(detail.source?.startLine, 2);
    assert.equal(detail.source?.pageId, "page-a");
    assert.equal(detail.source?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer open-source explicit options override combined launch flag", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource(
      {
        sourceHash: "#src=main.tex&line=2&column=4",
        launch: true
      },
      { launch: false }
    );
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer preview legacy launch-only object still previews selected source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdPreviewSelectedSource({ launch: true });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.source?.file, "main.tex");
    assert.equal(detail.source?.startLine, 2);
    assert.equal(detail.source?.pageId, "page-a");
    assert.equal(detail.source?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer preview ignores combined launch flag on direct input object", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: true
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer preview accepts source-hash-only input object without prior selection", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer preview launch-only object still falls back to selected source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdPreviewSelectedSource({ launch: true });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.source?.file, "main.tex");
    assert.equal(detail.source?.startLine, 2);
    assert.equal(detail.source?.pageId, "page-a");
    assert.equal(detail.source?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer preview ignores conflicting launch flag on combined direct input", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: true
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.launched, false);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].previewOnly, true);
  });
});

test("viewer open-source combined preview input without applied revision returns local detail without fetching", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const openEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      openEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    await flush();

    const nonStateCalls = fetchCalls.filter((call) => new URL(call.url).pathname !== "/api/state");
    assert.deepEqual(nonStateCalls, []);
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.request, {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.rev, 0);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(openEvents.length, 1);
    assert.deepEqual(openEvents[0], detail);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer preview conflicting launch input without applied revision returns preview detail without fetching", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const openEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      openEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: true
    });
    await flush();

    const nonStateCalls = fetchCalls.filter((call) => new URL(call.url).pathname !== "/api/state");
    assert.deepEqual(nonStateCalls, []);
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.request, {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.rev, 0);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(openEvents.length, 1);
    assert.deepEqual(openEvents[0], detail);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer jump and hover canonical object input without applied revision return null without fetching", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const jumpResolvedEvents = [];
    const jumpFailedEvents = [];
    const hoverResolvedEvents = [];
    const hoverFailedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      jumpResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-failed", (event) => {
      jumpFailedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      hoverResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-failed", (event) => {
      hoverFailedEvents.push(event.detail);
    });

    const jumpDetail = await window.latexdJumpToSource({
      file: "wrong.tex",
      line: 9,
      column: 1,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    const hoverDetail = await window.latexdHoverSource({
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const nonStateCalls = fetchCalls.filter((call) => new URL(call.url).pathname !== "/api/state");
    assert.deepEqual(nonStateCalls, []);
    assert.equal(jumpDetail, null);
    assert.equal(hoverDetail, null);
    assert.equal(jumpResolvedEvents.length, 0);
    assert.equal(jumpFailedEvents.length, 0);
    assert.equal(hoverResolvedEvents.length, 0);
    assert.equal(hoverFailedEvents.length, 0);
  });
});

test("viewer open-source and preview without request stay silent without an applied revision", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const openDetail = await window.latexdOpenSelectedSource();
    const previewDetail = await window.latexdPreviewSelectedSource({});
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(openDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer open-source and preview without request stay silent with an applied revision", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const openDetail = await window.latexdOpenSelectedSource();
    const openLaunchOnlyDetail = await window.latexdOpenSelectedSource({ launch: false });
    const previewDetail = await window.latexdPreviewSelectedSource({});
    const previewNullDetail = await window.latexdPreviewSelectedSource(null);
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(openDetail, null);
    assert.equal(openLaunchOnlyDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(previewNullDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer jump and hover without request stay silent without an applied revision", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const jumpResolvedEvents = [];
    const jumpFailedEvents = [];
    const hoverResolvedEvents = [];
    const hoverFailedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      jumpResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-failed", (event) => {
      jumpFailedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      hoverResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-failed", (event) => {
      hoverFailedEvents.push(event.detail);
    });

    const jumpDetail = await window.latexdJumpToSource({});
    const hoverDetail = await window.latexdHoverSource();
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(jumpDetail, null);
    assert.equal(hoverDetail, null);
    assert.equal(jumpResolvedEvents.length, 0);
    assert.equal(jumpFailedEvents.length, 0);
    assert.equal(hoverResolvedEvents.length, 0);
    assert.equal(hoverFailedEvents.length, 0);
  });
});

test("viewer jump and hover without request stay silent with an applied revision", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const jumpResolvedEvents = [];
    const jumpFailedEvents = [];
    const hoverResolvedEvents = [];
    const hoverFailedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      jumpResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-failed", (event) => {
      jumpFailedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      hoverResolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-failed", (event) => {
      hoverFailedEvents.push(event.detail);
    });

    const jumpNoArgDetail = await window.latexdJumpToSource();
    const jumpDetail = await window.latexdJumpToSource({});
    const hoverEmptyObjectDetail = await window.latexdHoverSource({});
    const hoverDetail = await window.latexdHoverSource(null);
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(jumpNoArgDetail, null);
    assert.equal(jumpDetail, null);
    assert.equal(hoverEmptyObjectDetail, null);
    assert.equal(hoverDetail, null);
    assert.equal(jumpResolvedEvents.length, 0);
    assert.equal(jumpFailedEvents.length, 0);
    assert.equal(hoverResolvedEvents.length, 0);
    assert.equal(hoverFailedEvents.length, 0);
  });
});

test("viewer open-source and preview stay silent after full preview refresh clears selected source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush, sockets }) => {
    assert.equal(sockets.length, 1);

    const selectedEvents = [];
    window.addEventListener("latexd:source-selected", (event) => {
      selectedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready",
        rev: 16,
        pdf_url: "/artifacts/rev/16/main.pdf",
        page_ids: ["page-a"],
        page_artifacts: [
          {
            page_id: "page-a",
            pdf_url: "/artifacts/rev/16/pages/page-a.pdf",
            svg_url: "/artifacts/rev/16/pages/page-a.svg"
          }
        ]
      })
    }));
    await flush();

    assert.deepEqual(selectedEvents.at(-1), {
      rev: 16,
      source: null
    });

    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    const callCountBefore = fetchCalls.length;

    const openDetail = await window.latexdOpenSelectedSource();
    const previewDetail = await window.latexdPreviewSelectedSource();
    await flush();

    assert.equal(fetchCalls.length, callCountBefore);
    assert.equal(openDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer open-source and preview stay silent after patch-pages clears hovered source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush, sockets }) => {
    assert.equal(sockets.length, 1);

    const hoveredEvents = [];
    window.addEventListener("latexd:source-hovered", (event) => {
      hoveredEvents.push(event.detail);
    });

    await window.latexdHoverSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "patch_pages",
        rev: 16,
        ops: [
          {
            op: "replace_page",
            index: 0,
            page_id: "page-a",
            pdf_url: "/artifacts/rev/16/pages/page-a.pdf",
            svg_url: "/artifacts/rev/16/pages/page-a.svg"
          }
        ]
      })
    }));
    await flush();

    assert.deepEqual(hoveredEvents.at(-1), {
      rev: 15,
      source: null
    });

    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    const callCountBefore = fetchCalls.length;

    const openDetail = await window.latexdOpenSelectedSource();
    const previewDetail = await window.latexdPreviewSelectedSource();
    await flush();

    assert.equal(fetchCalls.length, callCountBefore);
    assert.equal(openDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer open-source and preview stay silent after syncmap refresh clears selected source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush, sockets }) => {
    assert.equal(sockets.length, 1);

    const selectedEvents = [];
    window.addEventListener("latexd:source-selected", (event) => {
      selectedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "ui_syncmap_ready",
        rev: 15,
        page_id: "page-a",
        page_width_px: 612,
        page_height_px: 792,
        page_source_start_utf8: 0,
        page_source_end_utf8: 5,
        page_output_start_utf8: 0,
        page_output_end_utf8: 24,
        items: [
          {
            file: "main.tex",
            start_utf8: 0,
            end_utf8: 5,
            output_start_utf8: 0,
            output_end_utf8: 24,
            start_line: 1,
            end_line: 1,
            left_px: 72,
            right_px: 144,
            top_px: 0,
            bottom_px: 100
          }
        ]
      })
    }));
    await flush();

    assert.deepEqual(selectedEvents.at(-1), {
      rev: 15,
      source: null
    });

    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    const callCountBefore = fetchCalls.length;

    const openDetail = await window.latexdOpenSelectedSource();
    const previewDetail = await window.latexdPreviewSelectedSource();
    await flush();

    assert.equal(fetchCalls.length, callCountBefore);
    assert.equal(openDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer open-source and preview stay silent after syncmap refresh clears hovered source", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush, sockets }) => {
    assert.equal(sockets.length, 1);

    const hoveredEvents = [];
    window.addEventListener("latexd:source-hovered", (event) => {
      hoveredEvents.push(event.detail);
    });

    await window.latexdHoverSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "ui_syncmap_ready",
        rev: 15,
        page_id: "page-a",
        page_width_px: 612,
        page_height_px: 792,
        page_source_start_utf8: 0,
        page_source_end_utf8: 5,
        page_output_start_utf8: 0,
        page_output_end_utf8: 24,
        items: [
          {
            file: "main.tex",
            start_utf8: 0,
            end_utf8: 5,
            output_start_utf8: 0,
            output_end_utf8: 24,
            start_line: 1,
            end_line: 1,
            left_px: 72,
            right_px: 144,
            top_px: 0,
            bottom_px: 100
          }
        ]
      })
    }));
    await flush();

    assert.deepEqual(hoveredEvents.at(-1), {
      rev: 15,
      source: null
    });

    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    const callCountBefore = fetchCalls.length;

    const openDetail = await window.latexdOpenSelectedSource();
    const previewDetail = await window.latexdPreviewSelectedSource();
    await flush();

    assert.equal(fetchCalls.length, callCountBefore);
    assert.equal(openDetail, null);
    assert.equal(previewDetail, null);
    assert.equal(intentEvents.length, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer open-source failure emits explicit failed event", async () => {
  await withViewerBrowserHarness({ openSourceStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource("#src=main.tex&line=2&column=4");
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.launchRequested, true);
    assert.equal(detail.previewOnly, false);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.error, "latexd request failed: 500");
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(failedEvents[0].error, "latexd request failed: 500");
    assert.equal(failedEvents[0].launchRequested, true);
    assert.equal(failedEvents[0].previewOnly, false);
  });
});

test("viewer preview failure preserves selected-source fallback detail", async () => {
  await withViewerBrowserHarness({ openSourceStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const detail = await window.latexdPreviewSelectedSource({ launch: true });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4,
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.equal(detail.source?.file, "main.tex");
    assert.equal(detail.source?.startLine, 2);
    assert.equal(detail.source?.pageId, "page-a");
    assert.equal(detail.source?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.error, "latexd request failed: 500");
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 1);
    assert.equal(failedEvents[0].previewOnly, true);
    assert.equal(failedEvents[0].source?.pageId, "page-a");
  });
});

test("viewer preview failure ignores conflicting launch flag on direct input", async () => {
  await withViewerBrowserHarness({ openSourceStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    const resolvedEvents = [];
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource({
      sourceHash: "#src=main.tex&line=2&column=4",
      launch: true
    });
    await flush();

    const openSourceCall = fetchCalls.find((call) => call.url === "http://example.test/api/open-source/15");
    assert.ok(openSourceCall);
    assert.deepEqual(JSON.parse(openSourceCall.body), {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(detail.error, "latexd request failed: 500");
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 1);
    assert.equal(failedEvents[0].previewOnly, true);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
  });
});

test("viewer source jump failure emits explicit failed event", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-failed", (event) => {
      failedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const result = await window.latexdJumpToSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url === "http://example.test/api/source-jump/15?file=main.tex&line=2&column=4");
    assert.ok(jumpCall);
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].request, {
      file: "main.tex",
      offset: null,
      line: 2,
      column: 4
    });
    assert.equal(failedEvents[0].rev, 15);
    assert.equal(failedEvents[0].error, "latexd request failed: 500");
    assert.equal(failedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer source jump direct hash failure preserves canonical source detail", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    window.addEventListener("latexd:source-jump-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const result = await window.latexdJumpToSource("#src=main.tex&line=2&column=4");
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.deepEqual(result.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(failedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer source jump direct object failure prefers source hash over inconsistent explicit fields", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    window.addEventListener("latexd:source-jump-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const result = await window.latexdJumpToSource({
      file: "wrong.tex",
      line: 9,
      column: 1,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.deepEqual(result.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
  });
});

test("viewer hover source failure emits explicit failed event", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    const resolvedEvents = [];
    window.addEventListener("latexd:source-hover-failed", (event) => {
      failedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const result = await window.latexdHoverSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url === "http://example.test/api/source-jump/15?file=main.tex&line=2&column=4");
    assert.ok(jumpCall);
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 1);
    assert.equal(failedEvents[0].error, "latexd request failed: 500");
    assert.equal(failedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer hover direct hash failure preserves canonical source detail", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    window.addEventListener("latexd:source-hover-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const result = await window.latexdHoverSource("#src=main.tex&line=2&column=4");
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.deepEqual(result.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(failedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer hover direct object failure prefers source hash over inconsistent explicit fields", async () => {
  await withViewerBrowserHarness({ sourceJumpStatus: 500 }, async ({ window, fetchCalls, flush }) => {
    const failedEvents = [];
    window.addEventListener("latexd:source-hover-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const result = await window.latexdHoverSource({
      file: "wrong.tex",
      line: 9,
      column: 1,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.deepEqual(result.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(result.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(result.error, "latexd request failed: 500");
    assert.equal(failedEvents.length, 1);
    assert.deepEqual(failedEvents[0].source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(failedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer open-source without an applied revision returns immediate local detail", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdOpenSelectedSource("#src=main.tex&line=2&column=4");
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(detail.rev, 0);
    assert.deepEqual(detail.request, {
      source_hash: "#src=main.tex&line=2&column=4"
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, true);
    assert.equal(detail.previewOnly, false);
    assert.equal(intentEvents.length, 1);
    assert.equal(intentEvents[0].rev, 0);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer preview without an applied revision returns immediate local detail", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const intentEvents = [];
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:open-source", (event) => {
      intentEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:open-source-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdPreviewSelectedSource("#src=main.tex&line=2&column=4");
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(detail.rev, 0);
    assert.deepEqual(detail.request, {
      source_hash: "#src=main.tex&line=2&column=4",
      launch: false
    });
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.launchRequested, false);
    assert.equal(detail.previewOnly, true);
    assert.equal(intentEvents.length, 1);
    assert.equal(intentEvents[0].previewOnly, true);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer source jump without an applied revision returns null and makes no request", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdJumpToSource("#src=main.tex&line=2&column=4");
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(detail, null);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer source hover without an applied revision returns null and makes no request", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-hover-failed", (event) => {
      failedEvents.push(event.detail);
    });

    const detail = await window.latexdHoverSource("#src=main.tex&line=2&column=4");
    await flush();

    assert.equal(fetchCalls.length, 1);
    assert.equal(fetchCalls[0].url, "http://example.test/api/state");
    assert.equal(detail, null);
    assert.equal(resolvedEvents.length, 0);
    assert.equal(failedEvents.length, 0);
  });
});

test("viewer startup source hash auto-jumps once after state load", async () => {
  await withViewerBrowserHarness({
    initialHash: "#src=main.tex&line=2&column=4"
  }, async ({ window, fetchCalls, flush }) => {
    const jumpCallsBeforeOpen = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsBeforeOpen.length, 1);
    const jumpUrl = new URL(jumpCallsBeforeOpen[0].url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), null);
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");

    const detail = await window.latexdOpenSelectedSource();
    await flush();

    const jumpCallsAfterOpen = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    const openSourceCalls = fetchCalls.filter((call) =>
      call.url === "http://example.test/api/open-source/15"
    );
    assert.equal(jumpCallsAfterOpen.length, 1);
    assert.equal(openSourceCalls.length, 1);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.item?.sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer startup source hash waits for first applied revision before flushing", async () => {
  await withViewerBrowserHarness({
    initialHash: "#src=main.tex&line=2&column=4",
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush, sockets }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const initialJumpCalls = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/")
    );
    assert.equal(initialJumpCalls.length, 0);

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready",
        rev: 15,
        pdf_url: "/artifacts/rev/15/main.pdf",
        page_ids: ["page-a"],
        page_artifacts: [
          {
            page_id: "page-a",
            pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
            svg_url: "/artifacts/rev/15/pages/page-a.svg"
          }
        ]
      })
    }));
    await flush();

    const jumpCallsAfterRefresh = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterRefresh.length, 1);
    const jumpUrl = new URL(jumpCallsAfterRefresh[0].url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), null);
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");

    const detail = await window.latexdOpenSelectedSource();
    await flush();

    const openSourceCalls = fetchCalls.filter((call) =>
      call.url === "http://example.test/api/open-source/15"
    );
    assert.equal(openSourceCalls.length, 1);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.item?.sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer hashchange source hash auto-jumps immediately with an applied revision", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    window.location.hash = "#src=main.tex&line=2&column=4";
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCalls = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCalls.length, 1);
    const jumpUrl = new URL(jumpCalls[0].url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), null);
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer repeated identical hashchange does not duplicate source jump work", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    window.location.hash = "#src=main.tex&line=2&column=4";
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCalls = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCalls.length, 1);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer hashchange source hash waits for first applied revision before flushing", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush, sockets }) => {
    const resolvedEvents = [];
    const failedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });
    window.addEventListener("latexd:source-jump-failed", (event) => {
      failedEvents.push(event.detail);
    });

    window.location.hash = "#src=main.tex&line=2&column=4";
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const initialJumpCalls = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/")
    );
    assert.equal(initialJumpCalls.length, 0);

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready",
        rev: 15,
        pdf_url: "/artifacts/rev/15/main.pdf",
        page_ids: ["page-a"],
        page_artifacts: [
          {
            page_id: "page-a",
            pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
            svg_url: "/artifacts/rev/15/pages/page-a.svg"
          }
        ]
      })
    }));
    await flush();

    const jumpCallsAfterRefresh = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterRefresh.length, 1);
    const jumpUrl = new URL(jumpCallsAfterRefresh[0].url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), null);
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(failedEvents.length, 0);

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "patch_pages",
        rev: 15,
        ops: []
      })
    }));
    await flush();

    const jumpCallsAfterPatch = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterPatch.length, 1);
  });
});

test("viewer repeated identical hashchange before first applied revision flushes once", async () => {
  await withViewerBrowserHarness({
    stateResponse: {
      current_rev: 0,
      last_applied_rev: 0,
      pdf_url: "",
      page_ids: [],
      page_artifacts: []
    }
  }, async ({ window, fetchCalls, flush, sockets }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    window.location.hash = "#src=main.tex&line=2&column=4";
    window.dispatchEvent(new Event("hashchange"));
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsBeforeRefresh = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/")
    );
    assert.equal(jumpCallsBeforeRefresh.length, 0);

    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready",
        rev: 15,
        pdf_url: "/artifacts/rev/15/main.pdf",
        page_ids: ["page-a"],
        page_artifacts: [
          {
            page_id: "page-a",
            pdf_url: "/artifacts/rev/15/pages/page-a.pdf",
            svg_url: "/artifacts/rev/15/pages/page-a.svg"
          }
        ]
      })
    }));
    await flush();

    const jumpCallsAfterRefresh = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterRefresh.length, 1);
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("viewer startup source hash ignores repeated identical hashchange after auto-jump", async () => {
  await withViewerBrowserHarness({
    initialHash: "#src=main.tex&line=2&column=4"
  }, async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const jumpCallsBeforeRepeat = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsBeforeRepeat.length, 1);

    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsAfterRepeat = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterRepeat.length, 1);
    assert.equal(resolvedEvents.length, 0);
  });
});

test("viewer hashchange source hash ignores repeated identical hashchange after resolution", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    window.location.hash = "#src=main.tex&line=2&column=4";
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsAfterFirstHashchange = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterFirstHashchange.length, 1);
    assert.equal(resolvedEvents.length, 1);

    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsAfterSecondHashchange = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterSecondHashchange.length, 1);
    assert.equal(resolvedEvents.length, 1);
  });
});

test("viewer select source returns resolved jump detail payload", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.item?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.absoluteFile, "/tmp/project/main.tex");
    assert.equal(detail.fileUri, "file:///tmp/project/main.tex");
    assert.equal(detail.line, 2);
    assert.equal(detail.column, 4);
    assert.equal(detail.editorPreviewKind, "none");
    assert.equal(detail.editorLaunchSupported, false);
    assert.equal(detail.response?.page_id, "page-a");
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(resolvedEvents[0].response?.page_id, "page-a");
  });
});

test("viewer hashchange matching selected source hash does not duplicate source jump work", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdSelectSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const jumpCallsAfterSelect = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterSelect.length, 1);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(window.location.hash, "#src=main.tex&line=2&column=4");
    assert.equal(resolvedEvents.length, 1);

    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsAfterHashchange = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterHashchange.length, 1);
    assert.equal(resolvedEvents.length, 1);
  });
});

test("viewer explicit column-one hashchange matches omitted selected source hash", async () => {
  await withViewerBrowserHarness({
    sourceJumpResponse: {
      column: 1,
      column0: 0,
      source_hash: ""
    }
  }, async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-jump-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdSelectSource({ file: "main.tex", line: 2, column: 1 });
    await flush();

    const jumpCallsAfterSelect = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterSelect.length, 1);
    assert.equal(detail.column, 1);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2");
    assert.equal(window.location.hash, "#src=main.tex&line=2");
    assert.equal(resolvedEvents.length, 1);

    window.location.hash = "#src=main.tex&line=2&column=1";
    window.dispatchEvent(new Event("hashchange"));
    await flush();

    const jumpCallsAfterEquivalentHashchange = fetchCalls.filter((call) =>
      call.url.startsWith("http://example.test/api/source-jump/15?")
    );
    assert.equal(jumpCallsAfterEquivalentHashchange.length, 1);
    assert.equal(resolvedEvents.length, 1);
  });
});

test("viewer jump accepts canonical source hash direct input", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const detail = await window.latexdJumpToSource("#src=main.tex&line=2&column=4");
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.line, 2);
    assert.equal(detail.column, 4);
  });
});

test("viewer jump direct object input prefers source hash over inconsistent explicit fields", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const detail = await window.latexdJumpToSource({
      file: "wrong.tex",
      line: 9,
      column: 1,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    const jumpUrl = new URL(jumpCall.url);
    assert.equal(jumpUrl.searchParams.get("source_hash"), "#src=main.tex&line=2&column=4");
    assert.equal(jumpUrl.searchParams.get("file"), "main.tex");
    assert.equal(jumpUrl.searchParams.get("line"), "2");
    assert.equal(jumpUrl.searchParams.get("column"), "4");
    assert.deepEqual(detail.source, {
      file: "main.tex",
      startLine: 2,
      startColumn: 4,
      sourceHash: "#src=main.tex&line=2&column=4"
    });
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.line, 2);
    assert.equal(detail.column, 4);
  });
});

test("viewer hover source returns resolved hover detail payload", async () => {
  await withViewerBrowserHarness(async ({ window, fetchCalls, flush }) => {
    const resolvedEvents = [];
    window.addEventListener("latexd:source-hover-resolved", (event) => {
      resolvedEvents.push(event.detail);
    });

    const detail = await window.latexdHoverSource({ file: "main.tex", line: 2, column: 4 });
    await flush();

    const jumpCall = fetchCalls.find((call) => call.url.startsWith("http://example.test/api/source-jump/15?"));
    assert.ok(jumpCall);
    assert.equal(detail.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.item?.pageId, "page-a");
    assert.equal(detail.item?.sourceHash, "#src=main.tex&line=2&column=4");
    assert.equal(detail.editorPreviewKind, "none");
    assert.equal(detail.editorLaunchSupported, false);
    assert.equal(detail.response?.page_id, "page-a");
    assert.equal(resolvedEvents.length, 1);
    assert.equal(resolvedEvents[0].item?.pageId, "page-a");
    assert.equal(resolvedEvents[0].sourceHash, "#src=main.tex&line=2&column=4");
  });
});

test("pages without SVG are drawn, and an edited page keeps its picture until then", async () => {
  const drawn = [];
  const artifacts = (rev, ids) => ids.map((id) => ({
    page_id: id, pdf_url: `/artifacts/rev/${rev}/pages/${id}.pdf`, svg_url: null
  }));
  await withViewerBrowserHarness({
    driveAnimationFrames: true,
    stateResponse: { page_ids: ["page-a", "page-b"], page_artifacts: artifacts(15, ["page-a", "page-b"]) },
    hostOptions: {
      drawPage: (url, scale) => new Promise((resolve, reject) => {
        drawn.push({ url, scale, resolve, reject });
      })
    }
  }, async ({ sockets, elements, flush, viewer }) => {
    const cards = () => elements.get("preview-stack").children;
    const canvas = (index) => cards()[index].querySelector(".page-canvas");
    await flush();
    assert.deepEqual(drawn.map(({ url }) => url), [
      "/artifacts/rev/15/pages/page-a.pdf", "/artifacts/rev/15/pages/page-b.pdf"
    ]);
    for (const request of drawn) {
      request.resolve({ bitmap: { width: 816, height: 1056 }, text: request.url, width: 816, height: 1056 });
    }
    await viewer.drawn();
    await flush();
    const [first, second] = [canvas(0), canvas(1)];
    assert.equal(first.dataset.drawn, "true");
    assert.equal(cards()[0].querySelector(".page-frame").hidden, true);
    assert.equal(cards()[0].querySelector(".page-stage").style.width, "816px");
    assert.equal(cards()[0].querySelector(".page-text").textContent, drawn[0].url);

    sockets[0].readyState = 1;
    sockets[0].dispatchEvent(new MessageEvent("message", {
      data: JSON.stringify({
        type: "full_pdf_ready", rev: 16, pdf_url: "/artifacts/rev/16/main.pdf",
        page_ids: ["page-a", "page-c"], page_artifacts: artifacts(16, ["page-a", "page-c"])
      })
    }));
    await flush();
    // The unchanged page is not drawn again.
    assert.deepEqual(drawn.slice(2).map(({ url }) => url), ["/artifacts/rev/16/pages/page-c.pdf"]);
    assert.equal(canvas(0), first);
    assert.equal(canvas(1), second);
    assert.equal(second.picture.width, 816);
    assert.equal(second.dataset.drawn, undefined);
    assert.equal(cards()[1].querySelector(".page-stage").style.width, "816px");
    for (const _ of [1, 2]) {
      drawn.at(-1).reject(new Error("HTTP 500"));
      await flush();
      await flush();
    }
    assert.equal(drawn.length, 4);
    assert.equal(cards()[1].querySelector(".page-stage").hidden, true);
    assert.match(cards()[1].querySelector(".page-frame").src, /page-c\.pdf/);
  });
});

test("a jump to a source that is visible already does not scroll", async () => {
  await withViewerBrowserHarness({ driveAnimationFrames: true }, async ({ elements, flush, window }) => {
    await flush();
    const scrolled = [];
    const frame = elements.get("frame");
    frame.scrollTo = ({ top }) => { scrolled.push(top); };
    await window.latexdJumpToSource({ file: "main.tex", line: 2, column: 4 });
    await flush();
    assert.deepEqual(scrolled, []);
    // The source ends 220 pixels below the upper edge of the page.
    frame.getBoundingClientRect = () => ({ top: 0, bottom: 200, height: 200, left: 0, right: 612, width: 612 });
    await window.latexdJumpToSource({ file: "main.tex", line: 2, column: 4 });
    await flush();
    assert.equal(scrolled.length, 1);
  });
});
