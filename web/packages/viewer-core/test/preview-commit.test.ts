import test from "node:test";
import assert from "node:assert/strict";
import { initialState, reduce } from "../src/index.ts";

function commit(base: number, rev: number, ids = ["a", "b"], ops = []) {
  return {
    type: "preview_committed", base_preview_rev: base, new_preview_rev: rev,
    pdf_url: `/artifacts/rev/${rev}/main.pdf`, page_ids: ids,
    page_artifacts: ids.map((id) => ({ page_id: id, pdf_url: `/${id}.pdf` })), ops,
    source_snapshot: [{ file: "main.tex", content: `source ${rev}`, line_count: 1 }],
    render_ir_artifacts: { events_url: `/artifacts/rev/${rev}/events.json` }
  };
}

test("preview commits publish pages and sources together while retaining the selected page", () => {
  let state = reduce(initialState, commit(0, 1));
  state = reduce(state, { type: "ui_page_changed", page: 2 });
  state = reduce(state, { type: "build_started", rev: 2, changed_files: ["main.tex"] });
  assert.equal(state.sourceFiles["main.tex"].content, "source 1");
  state = reduce(state, commit(1, 2, ["x", "a", "b"], [
    { op: "insert_page", index: 0, page_id: "x", pdf_url: "/x.pdf" }
  ]));
  assert.deepEqual(state.pageIds, ["x", "a", "b"]);
  assert.equal(state.currentPage, 3);
  assert.equal(state.lastAppliedRev, 2);
  assert.equal(state.sourceFiles["main.tex"].content, "source 2");
  assert.equal(state.sourceFiles["main.tex"].rev, 2);
  assert.equal(state.renderIrArtifacts.events_url, "/artifacts/rev/2/events.json");
  assert.deepEqual(state.pendingPagePatchOps, []);
});

test("a unique label match outweighs source overlap, surviving paint and patch positions", () => {
  const state = reduce(initialState, {
    ...commit(0, 1),
    page_anchors: { a: { labels: ["section"], sources: ["first", "second"] } }
  });
  const next = reduce(state, {
    ...commit(1, 2, ["new", "a", "moved"], [
      { op: "replace_page", index: 0, page_id: "new", pdf_url: "/new.pdf" },
      { op: "replace_page", index: 1, page_id: "a", pdf_url: "/a.pdf" },
      { op: "insert_page", index: 2, page_id: "moved", pdf_url: "/moved.pdf" }
    ]),
    page_anchors: {
      new: { labels: [], sources: ["first", "second"] },
      moved: { labels: ["section"], sources: [] }
    }
  });
  assert.equal(next.currentPage, 3);
});

test("resync follows the strongest source overlap and stores anchors for the next commit", () => {
  const state = reduce(initialState, {
    ...commit(0, 1),
    page_anchors: { a: { labels: ["x", "y"], sources: ["one", "two", "three"] } }
  });
  const missed = reduce(state, commit(2, 3));
  const recovered = reduce(missed, { type: "ui_preview_snapshot", snapshot: {
    ...commit(2, 3, ["a", "moved"]), current_rev: 3, last_applied_rev: 3,
    page_anchors: {
      a: { labels: ["x"], sources: ["one"] },
      moved: { labels: ["y"], sources: ["two", "three", "new"] }
    }
  } });
  assert.equal(recovered.currentPage, 2);
  const next = reduce(recovered, {
    ...commit(3, 4, ["edited", "moved"]),
    page_anchors: { edited: { labels: [], sources: ["new"] } }
  });
  assert.equal(next.currentPage, 1);
});

test("ambiguous anchors and absent anchors fall back to a surviving ID before replacements", () => {
  for (const anchors of [undefined, {
    a: { labels: [], sources: ["first"] },
    b: { labels: [], sources: ["second"] }
  }]) {
    const first = reduce(initialState, {
      ...commit(0, 1),
      page_anchors: { b: { labels: [], sources: ["first", "second"] } }
    });
    const state = reduce(first, { type: "ui_page_changed", page: 2 });
    const next = reduce(state, {
      ...commit(1, 2, ["b", "a"], [
        { op: "replace_page", index: 0, page_id: "b", pdf_url: "/b.pdf" },
        { op: "replace_page", index: 1, page_id: "a", pdf_url: "/a.pdf" }
      ]),
      page_anchors: anchors
    });
    assert.equal(next.currentPage, 1);
    assert.deepEqual(next.pageAnchors, anchors ?? {});
  }
});

test("a temporary duplicate ID cannot redirect the selected page's replacement", () => {
  const state = reduce(initialState, commit(0, 1, ["a", "b", "c"]));
  const next = reduce(state, commit(1, 2, ["b", "x", "c"], [
    { op: "replace_page", index: 0, page_id: "b", pdf_url: "/b.pdf" },
    { op: "replace_page", index: 1, page_id: "x", pdf_url: "/x.pdf" }
  ]));
  assert.equal(next.currentPage, 1);
});

test("a skipped build or resync keeps the single edited page in view without a patch", () => {
  const original = reduce(initialState, commit(0, 1, ["a", "b", "c"]));
  for (const page of [1, 2, 3]) {
    const state = reduce(original, { type: "ui_page_changed", page });
    const ids = ["a", "b", "c"];
    ids[page - 1] = "edited";
    const message = commit(1, 3, ids);
    const next = reduce(state, message);
    assert.equal(next.currentPage, page);
    const resynced = reduce(state, { type: "ui_preview_snapshot", snapshot: {
      ...message, current_rev: 3, last_applied_rev: 3
    } });
    assert.equal(resynced.currentPage, page);
  }
});

test("a single changed position cannot override a source anchor or explicit deletion", () => {
  const state = reduce(initialState, {
    ...commit(0, 1), page_anchors: { a: { labels: ["section"], sources: [] } }
  });
  const moved = reduce(state, {
    ...commit(1, 3, ["edited", "b"]),
    page_anchors: { b: { labels: ["section"], sources: [] } }
  });
  assert.equal(moved.currentPage, 2);
  const deleted = reduce(state, commit(1, 2, ["edited", "b"], [
    { op: "delete_page", index: 0 },
    { op: "insert_page", index: 0, page_id: "edited", pdf_url: "/edited.pdf" }
  ]));
  assert.equal(deleted.currentPage, 2);
  assert.equal(reduce(state, commit(1, 3, ["new", "b", "extra"])).currentPage, 2);
});

test("without a surviving ID the explicit replacement is used, with authoritative manifest URLs", () => {
  let state = reduce(initialState, commit(0, 1));
  state = reduce(state, {
    type: "ui_tiles_ready", rev: 1, page_id: "b", zoom_bucket: 100,
    tile_size: 256, items: [{ tile_x: 0, tile_y: 0, png_url: "/old.png" }]
  });
  assert.ok(state.tileLayers.b);
  const message = commit(1, 2, ["x", "edited", "b"], [
    { op: "insert_page", index: 0, page_id: "x", pdf_url: "/x.pdf" },
    { op: "replace_page", index: 1, page_id: "edited", pdf_url: "/obsolete.pdf" }
  ]);
  message.page_artifacts[2].pdf_url = "/regenerated.pdf";
  const next = reduce(state, message);
  assert.equal(next.currentPage, 2);
  assert.equal(next.pages[1].pdfUrl, "/edited.pdf");
  assert.equal(next.pages[2].pdfUrl, "/regenerated.pdf");
  assert.deepEqual(next.tileLayers, {});
});

test("missing base leaves last-good preview intact and requests a fresh manifest", () => {
  const good = reduce(initialState, commit(0, 1));
  const missing = reduce(good, commit(2, 3, ["wrong"]));
  assert.equal(missing.previewResyncRev, 3);
  assert.equal(missing.lastAppliedRev, 1);
  assert.strictEqual(missing.pages, good.pages);
  assert.strictEqual(missing.sourceFiles, good.sourceFiles);
  assert.strictEqual(reduce(missing, { type: "ui_preview_snapshot", snapshot: {
    last_applied_rev: 2, current_rev: 2
  } }), missing);
  const newest = commit(2, 3, ["new"]);
  const recovered = reduce(missing, { type: "ui_preview_snapshot", snapshot: {
    ...newest, current_rev: 4, last_applied_rev: 3, preview_protocol_version: 1,
    building: false, last_build_succeeded: false, diagnostics: [], changed_files: []
  } });
  assert.equal(recovered.previewResyncRev, 0);
  assert.equal(recovered.currentRev, 4);
  assert.equal(recovered.lastAppliedRev, 3);
  assert.deepEqual(recovered.pageIds, ["new"]);
  assert.equal(recovered.sourceFiles["main.tex"].content, "source 3");
});

test("out-of-order build notices do not prevent applying an already committed preview", () => {
  let state = reduce(initialState, commit(0, 1));
  state = reduce(state, { type: "build_started", rev: 3, changed_files: [] });
  state = reduce(state, { type: "build_finished", rev: 3, success: false });
  state = reduce(state, commit(1, 2));
  assert.equal(state.currentRev, 3);
  assert.equal(state.lastAppliedRev, 2);
  assert.equal(state.lastBuildSucceeded, false);
  assert.equal(state.building, false);
  assert.equal(state.sourceFiles["main.tex"].rev, 2);
  assert.strictEqual(reduce(state, commit(0, 1)), state);
  assert.strictEqual(reduce(state, commit(1, 2)), state);
});

test("split legacy messages cannot mutate a committed atomic preview", () => {
  const state = reduce(initialState, commit(0, 1));
  for (const message of [
    { type: "patch_pages", rev: 2, ops: [{ op: "delete_page", index: 0 }] },
    { type: "full_pdf_ready", rev: 2, pdf_url: "/bad.pdf", page_ids: ["wrong"] },
    { type: "source_snapshot", rev: 1, files: [] }
  ]) {
    assert.strictEqual(reduce(state, message), state);
  }
});

test("state resync updates an older preview without rolling back newer diagnostics", () => {
  let state = reduce(initialState, commit(0, 1));
  state = reduce(state, { type: "build_started", rev: 4, changed_files: ["latest.tex"] });
  state = reduce(state, { type: "diagnostics", rev: 4, items: [{ message: "latest failure" }] });
  const latest = commit(1, 3);
  state = reduce(state, { type: "ui_preview_snapshot", snapshot: {
    ...latest, current_rev: 3, last_applied_rev: 3, building: false,
    last_build_succeeded: true, diagnostics: [], changed_files: []
  } });
  assert.equal(state.currentRev, 4);
  assert.equal(state.lastAppliedRev, 3);
  assert.equal(state.building, true);
  assert.equal(state.diagnostics[0].message, "latest failure");
  assert.deepEqual(state.changedFiles, ["latest.tex"]);
});
