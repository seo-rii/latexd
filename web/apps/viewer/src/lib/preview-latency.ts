import { WASI_COMPILE_TIMEOUT_MS } from "./browser-compiler-protocol.ts";

const PREVIEW_TIMEOUT_MS = 30_000;

type Mode = "daemon" | "wasi";

type Sample = {
  mode: Mode;
  revision: number;
  inputs: number;
  firstEditToVisibleMs: number;
  editToSubmitMs: number;
  submitToCommitMs: number;
  commitToVisibleMs: number;
  editToVisibleMs: number;
};

type Edit = {
  file: string;
  first: number;
  last: number;
  inputs: number;
  request?: {
    mode: Mode;
    id: number;
    submitted: number;
    source: string;
    baseRevision: number;
    failedBuild: boolean;
  };
  painting?: AbortController;
};

type DaemonState = {
  currentRev: number;
  lastAppliedRev: number;
  building: boolean;
  lastBuildSucceeded: boolean | null;
  changedFiles: string[];
  pageIds: string[];
  sourceFiles: Record<string, { rev: number; content: string }>;
};

declare global {
  interface Window {
    latexdPreviewLatency?: () => ReturnType<PreviewLatency["snapshot"]>;
  }
}

// One pending edit burst. Only durations and revision numbers leave the tracker.
export class PreviewLatency {
  private edit?: Edit;
  private timeout?: ReturnType<typeof setTimeout>;
  private daemonRevision = 0;
  private daemonPages: string[] = [];
  private samples: Sample[] = [];
  private excluded = { failed: 0, superseded: 0, unchanged: 0, notVisible: 0, timedOut: 0 };

  constructor(
    private readonly waitForPaint: (
      mode: Mode, changed: Set<string>, signal: AbortSignal
    ) => Promise<boolean>,
    private readonly now = () => performance.now()
  ) {}

  input(file: string, timestamp: number) {
    const now = this.now();
    const last = timestamp > 0 && timestamp <= now ? timestamp : now;
    if (this.edit?.file === file && !this.edit.request) {
      this.edit.inputs++;
      this.edit.last = last;
      return;
    }
    this.cancel();
    this.edit = { file, first: last, last, inputs: 1 };
  }

  submit(mode: Mode, id: number, file: string, source: string, baseRevision = 0) {
    const edit = this.edit;
    if (!edit || edit.file !== file || edit.painting) return;
    edit.request = {
      mode, id, source, baseRevision, submitted: this.now(), failedBuild: false
    };
    // The worker owns the compile deadline. Discarding still-running builds
    // at the paint deadline systematically hides the slowest successful edits.
    this.armTimeout(mode === "wasi" ? WASI_COMPILE_TIMEOUT_MS + PREVIEW_TIMEOUT_MS : PREVIEW_TIMEOUT_MS);
  }

  private armTimeout(ms: number) {
    clearTimeout(this.timeout);
    this.timeout = setTimeout(() => this.cancel("timedOut"), ms);
  }

  failed(mode: Mode, id: number) {
    const request = this.edit?.request;
    if (request?.mode === mode && request.id === id) this.cancel("failed");
  }

  // Only called from the viewer reducer, after base-revision validation.
  daemonState(state: DaemonState) {
    const revision = state.lastAppliedRev;
    const previous = this.daemonPages;
    const advanced = revision > this.daemonRevision;
    if (advanced) {
      this.daemonRevision = revision;
      this.daemonPages = state.pageIds;
    }
    const edit = this.edit;
    if (!edit || edit.request?.mode !== "daemon") return;
    if (edit.painting) {
      if (advanced) this.cancel();
      return;
    }
    const request = edit.request;
    // Failed builds don't carry source snapshots. They may belong to an older
    // save, so keep waiting for an exact match until timeout or the next edit.
    if (state.currentRev > request.baseRevision && !state.building
      && state.lastBuildSucceeded === false && state.changedFiles.includes(edit.file)) {
      request.failedBuild = true;
    }
    if (!advanced || revision <= request.baseRevision) return;
    const source = state.sourceFiles[edit.file];
    if (source?.rev === revision && source.content === request.source) {
      request.failedBuild = false;
      void this.commit(revision, previous, state.pageIds);
    }
  }

  wasiCommitted(revision: number, previous: string[], pages: string[]) {
    const request = this.edit?.request;
    if (request?.mode === "wasi" && request.id === revision) {
      void this.commit(revision, previous, pages);
    }
  }

  private async commit(revision: number, previous: string[], pages: string[]) {
    const edit = this.edit;
    if (!edit?.request || edit.painting) return;
    const committed = this.now();
    const { mode, submitted } = edit.request;
    edit.request.source = "";
    // IDs describe content occurrences across repagination. A moved page can
    // already be decoded and visible while the actual edit is still offscreen.
    const changed = new Set(pages);
    for (const id of previous) changed.delete(id);
    if (!changed.size) {
      this.cancel("unchanged");
      return;
    }
    if (mode === "wasi") this.armTimeout(PREVIEW_TIMEOUT_MS);
    edit.painting = new AbortController();
    const painted = await this.waitForPaint(mode, changed, edit.painting.signal).catch(() => false);
    if (this.edit !== edit) return;
    if (!painted) {
      this.cancel("notVisible");
      return;
    }
    const visible = this.now();
    this.samples.push({
      mode, revision, inputs: edit.inputs,
      firstEditToVisibleMs: visible - edit.first,
      editToSubmitMs: submitted - edit.last,
      submitToCommitMs: committed - submitted,
      commitToVisibleMs: visible - committed,
      editToVisibleMs: visible - edit.last
    });
    if (this.samples.length > 100) this.samples.shift();
    clearTimeout(this.timeout);
    this.edit = undefined;
  }

  cancel(reason: keyof typeof this.excluded = "superseded") {
    if (!this.edit) return;
    this.excluded[this.edit.request?.failedBuild ? "failed" : reason]++;
    this.edit.painting?.abort();
    clearTimeout(this.timeout);
    this.edit = undefined;
  }

  snapshot() {
    const times = this.samples.map((sample) => sample.editToVisibleMs).sort((a, b) => a - b);
    const percentile = (p: number) => times[Math.ceil(times.length * p) - 1] ?? null;
    return {
      pending: !!this.edit,
      excluded: { ...this.excluded },
      p50Ms: percentile(0.5),
      p95Ms: percentile(0.95),
      samples: this.samples.map((sample) => ({ ...sample }))
    };
  }
}

// The browser exposes paint opportunities, not physical display timestamps.
// Require a changed page in the clipped viewport, decoded and still visible
// across two animation frames. PDF plug-ins expose no reliable page readiness, but the
// viewer marks the pages that it has drawn itself.
export async function waitForPreviewPaint(
  root: ParentNode, mode: Mode, changed: Set<string>, signal: AbortSignal
) {
  const viewport = mode === "wasi"
    ? root.querySelector(".browser-preview")
    : root.querySelector(".viewer-frame")?.shadowRoot?.querySelector("#frame");
  if (!viewport || document.hidden || signal.aborted) return false;
  const visible = (element: Element) => {
    if (signal.aborted || document.hidden || !element.isConnected) return false;
    const bounds = element.getBoundingClientRect();
    const clip = viewport.getBoundingClientRect();
    return Math.min(bounds.right, clip.right, innerWidth) > Math.max(bounds.left, clip.left, 0)
      && Math.min(bounds.bottom, clip.bottom, innerHeight) > Math.max(bounds.top, clip.top, 0);
  };
  const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  const painted = async (target: Element) => {
    const image = target instanceof HTMLImageElement ? target : null;
    const src = image?.src;
    if (image) await image.decode();
    for (let i = 0; i < 2; i++) {
      await frame();
      if (src !== image?.src || !visible(target)) throw new Error("Page left the preview");
    }
  };
  const candidates = [];
  for (const page of viewport.querySelectorAll<HTMLElement>("[data-page-id]")) {
    if (!changed.has(page.dataset.pageId!) || page.dataset.pageRendered === "false") continue;
    const target = page.querySelector(mode === "wasi"
      ? ":scope > svg, :scope > canvas"
      : ".page-image[src], .page-canvas[data-drawn]");
    if (!target || !visible(target)) continue;
    candidates.push(painted(target));
  }
  if (!candidates.length) return false;
  // Race the complete paint checks. The earliest decode may leave the viewport
  // during layout correction even when another changed page stays visible.
  return Promise.any(candidates).then(() => true, () => false);
}
