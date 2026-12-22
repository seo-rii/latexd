import test from "node:test";
import assert from "node:assert/strict";
import { initialState, reduce, replacedPages } from "../src/index.ts";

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

test("drafts replace pages in place without touching the published revision", () => {
  const artifacts = (ids: string[]) => ids.map((id) => ({ page_id: id, pdf_url: `/${id}.pdf` }));
  let state = reduce(initialState, commit(0, 1, ["a", "b", "c"]));
  state = reduce(state, { type: "ui_page_changed", page: 2 });
  state = reduce(state, { type: "build_started", rev: 2, changed_files: ["main.tex"] });
  const published = state;
  state = reduce(state, {
    type: "preview_draft", base_preview_rev: 1, rev: 2, page_artifacts: artifacts(["a", "b2", "c"])
  });
  assert.deepEqual(state.pageIds, ["a", "b2", "c"]);
  assert.equal(state.currentPage, 2, "the edited page stays selected");
  assert.strictEqual(state.pages[0], published.pages[0]);
  assert.equal(state.lastAppliedRev, 1);
  assert.equal(state.building, true);
  assert.strictEqual(state.sourceFiles, published.sourceFiles);
  assert.equal(state.pdfUrl, "/artifacts/rev/1/main.pdf");

  const committed = reduce(state, commit(1, 2, ["a", "b3", "c2"], [
    { op: "replace_page", index: 1, page_id: "b3", pdf_url: "/b3.pdf" },
    { op: "replace_page", index: 2, page_id: "c2", pdf_url: "/c2.pdf" }
  ]));
  assert.deepEqual(committed.pageIds, ["a", "b3", "c2"]);
  assert.equal(committed.currentPage, 2);
  assert.equal(committed.lastAppliedRev, 2);

  // A failed build ends in a resync, which restores the published pages.
  const resync = reduce(state, { type: "preview_resync_required", preview_rev: 1 });
  const restored = reduce(resync, { type: "ui_preview_snapshot", snapshot: {
    ...commit(0, 1, ["a", "b", "c"]), current_rev: 2, last_applied_rev: 1,
    preview_protocol_version: 1, building: false, last_build_succeeded: false,
    diagnostics: [], changed_files: []
  } });
  assert.deepEqual(restored.pageIds, ["a", "b", "c"]);
  assert.equal(restored.currentPage, 2);
});

test("drafts of superseded builds or an unknown base are ignored", () => {
  const good = reduce(initialState, commit(0, 1));
  const artifacts = [{ page_id: "x", pdf_url: "/x.pdf" }];
  for (const draft of [
    { base_preview_rev: 2, rev: 3, page_artifacts: artifacts },
    { base_preview_rev: 1, rev: 0, page_artifacts: artifacts },
    { base_preview_rev: 1, rev: 2, page_artifacts: [] }
  ]) {
    assert.strictEqual(reduce(good, { type: "preview_draft", ...draft }), good);
  }
  const first = reduce(initialState, {
    type: "preview_draft", base_preview_rev: 0, rev: 1, page_artifacts: artifacts
  });
  assert.deepEqual(first.pageIds, ["x"], "a first build can show pages before its commit");
  assert.deepEqual(reduce(first, commit(0, 1)).pageIds, ["a", "b"]);
});

test("a new page takes over the picture of the page it replaces", () => {
  const replaced = (before: string, after: string) =>
    Object.fromEntries(replacedPages([...before], [...after]));
  assert.deepEqual(replaced("abc", "aXc"), { X: "b" });
  assert.deepEqual(replaced("abc", "XYZ"), { X: "a", Y: "b", Z: "c" });
  assert.deepEqual(replaced("abc", "aXbc"), {}, "an inserted page has no picture yet");
  assert.deepEqual(replaced("abcd", "XaYd"), { Y: "b" }, "insertions before it do not matter");
  assert.deepEqual(replaced("abc", "ac"), {});
  assert.deepEqual(replaced("ab", "abXY"), {});
  assert.deepEqual(replaced("abc", "cXa"), {}, "pages that only moved keep their own");
  assert.deepEqual(replaced("", "ab"), {});
});
