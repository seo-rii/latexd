<script lang="ts">
  import { onMount, tick } from "svelte";
  import { replaceState } from "$app/navigation";
  import type { ViewerEvent } from "@latexd/viewer-core";
  import {
    createLatexdApiClient,
    createLatexdViewerRealtime,
    mountLatexdViewerHost,
    type LatexdServerMessage
  } from "$lib";
  import {
    compilerUrl,
    createBrowserCompiler,
    type BrowserBuildMetadata,
    type BrowserFontAsset
  } from "$lib/browser-compiler";
  import {
    materializeBrowserAssets,
    revokeBrowserAssetUrls
  } from "$lib/browser-assets";
  import type { BrowserSourceProvenance } from "$lib/browser-artifacts";
  import { initialBrowserEntry } from "$lib/browser-entry";
  import { decodeBrowserSource } from "$lib/browser-source";
  import {
    initialCompilerChoice,
    rememberCompilerChoice,
    withoutCompilerChoice,
    type BrowserCompilerChoice
  } from "$lib/compiler-choice";
  import { EditScheduler } from "$lib/edit-scheduler";
  import { PreviewLatency, waitForPreviewPaint } from "$lib/preview-latency";
  import {
    type BrowserPageSlot,
    countBrowserTextFallbacks,
    createBrowserPageObserver,
    reconcileBrowserPages
  } from "$lib/display-list-renderer";
  import {
    resolveBrowserSourceSelection,
    type BrowserSourceSelection
  } from "$lib/display-list-source";
  import DisplayListPage from "$lib/DisplayListPage.svelte";

  type EditorStatus = "idle" | "loading" | "ready" | "dirty" | "saving" | "saved" | "error";
  type EditorFocus = {
    file: string;
    line: number;
    column: number;
  };

  let viewerController: ReturnType<typeof mountLatexdViewerHost> | null = null;
  let apiClient: ReturnType<typeof createLatexdApiClient> | null = null;
  let editorNode = $state<HTMLTextAreaElement | null>(null);
  let previewPanel: HTMLElement;
  const latency = new PreviewLatency(async (mode, changed, signal) => {
    await tick();
    await (mode === "daemon" ? viewerController : enginePreview)?.drawn();
    return !signal.aborted && waitForPreviewPaint(previewPanel, mode, changed, signal);
  });
  let previewState = $state({
    currentRev: 0,
    lastAppliedRev: 0,
    building: false,
    lastBuildSucceeded: null as boolean | null,
    changedFiles: [] as string[],
    editorBridgeEnabled: false,
    socketPhase: "idle" as "idle" | "connecting" | "open" | "closed"
  });
  let availableFiles = $state<string[]>([]);
  let activeFile = $state("");
  let editorText = $state("");
  let editorStatus = $state<EditorStatus>("idle");
  let editorMessage = $state("Waiting for latexd to expose a source file.");
  let currentFocus = $state<EditorFocus | null>(null);
  let lastSavedContent = $state("");
  let loadSerial = 0;
  let saveSerial = 0;
  const editorSaves = new EditScheduler(saveEditor);
  let previewSyncTimer: ReturnType<typeof setTimeout> | null = null;
  let lastEditorSyncKey = "";
  let suppressEditorSyncUntil = 0;
  const browserOnly = import.meta.env.VITE_LATEXD_BROWSER_ONLY === "true";
  let browserMode = $state(browserOnly);
  let browserSlots = $state.raw<BrowserPageSlot[]>([]);
  const observeBrowserPage = createBrowserPageObserver();
  const browserPages = $derived(browserSlots.map((slot) => slot.page));
  let browserFonts = $state.raw<BrowserFontAsset[]>([]);
  let browserBuildMetadata = $state.raw<BrowserBuildMetadata | null>(null);
  let browserPreviewMode = $state<"display_list" | "pdf">("display_list");
  let browserZoomPercent = $state(100);
  let browserDiagnostics = $state<string[]>([]);
  let browserEventCount = $state(0);
  let browserCompileSerial = 0;
  let browserEntry = $state("main.tex");
  const browserEntries = $derived(availableFiles.filter((file) => /\.tex$/i.test(file)));
  const browserCompiler = createBrowserCompiler({ reuseImmutablePages: true });
  let compilerChoice = $state<BrowserCompilerChoice>("wasi");
  let engineModule = $state.raw<typeof import("$lib/engine-preview.svelte") | null>(null);
  let enginePreview = $state.raw<
    InstanceType<typeof import("$lib/engine-preview.svelte").EnginePreview> | null
  >(null);
  // The project that the pages of the engine show.
  let engineFiles: Record<string, Uint8Array> | null = null;
  // The same if the last build has succeeded.
  let engineCurrent: Record<string, Uint8Array> | null = null;
  let browserFiles = $state<Record<string, Uint8Array>>({});
  let browserTextFiles = $state<Record<string, string>>({});
  let browserRenderedTextFiles = $state<Record<string, string>>({});
  let browserPdfUrl = $state("");
  let browserAssetUrls = $state.raw<Record<string, string>>({});
  let browserHoveredSource = $state.raw<BrowserSourceSelection | null>(null);
  let browserSelectedSourceKey = $state<string | null>(null);
  const browserActiveSourceKey = $derived(
    browserHoveredSource?.key ?? browserSelectedSourceKey
  );
  const browserTextFallbackCount = $derived(
    countBrowserTextFallbacks(browserPages, browserFonts)
  );

  const browserStarterSource = `\\documentclass{article}
\\title{latexd in WebAssembly}
\\author{Browser preview}
\\date{}

\\begin{document}
\\maketitle

\\begin{abstract}
This document is compiled locally in your browser. No daemon is required.
\\end{abstract}

\\section{Try it}
Edit this source and the preview will rebuild with latexd's TeX VM.

Inline math such as $x^2 + y^2 = z^2$ and citations \\cite{demo} are preserved.

\\begin{thebibliography}{1}
\\bibitem{demo} The latexd browser compiler.
\\end{thebibliography}
\\end{document}`;

  onMount(() => {
    window.latexdPreviewLatency = () => latency.snapshot();
    const visibilityChanged = () => {
      if (document.hidden) latency.cancel("notVisible");
    };
    document.addEventListener("visibilitychange", visibilityChanged);
    if (browserOnly) {
      compilerChoice = initialCompilerChoice(new URL(location.href));
      void activateBrowserMode();
    }
    return () => {
      document.removeEventListener("visibilitychange", visibilityChanged);
      delete window.latexdPreviewLatency;
      latency.cancel();
      editorSaves.cancel();
      browserCompileSerial += 1;
      browserCompiler.dispose();
      enginePreview?.dispose();
      if (browserPdfUrl) {
        URL.revokeObjectURL(browserPdfUrl);
        browserPdfUrl = "";
      }
      revokeBrowserAssetUrls(browserAssetUrls, URL.revokeObjectURL);
      browserAssetUrls = {};
    };
  });

  function focusKeyForPosition(file: string, line: number, column: number) {
    return `${file}:${Math.max(1, Math.round(line))}:${Math.max(1, Math.round(column))}`;
  }

  function preferredInitialFile(files: string[]) {
    return previewState.changedFiles.find((file) => files.includes(file) && file.endsWith(".tex"))
      ?? files.find((file) => file.endsWith(".tex"))
      ?? files[0]
      ?? "";
  }

  const mountWorkspace = (node: HTMLDivElement) => {
    apiClient = createLatexdApiClient();
    const realtime = createLatexdViewerRealtime();
    const unsubscribeSocketStatus = realtime.status.subscribe((status) => {
      previewState.socketPhase = status.phase;
    });
    const unsubscribeSocketMessages = realtime.messages.subscribe((message) => {
      if (!message) {
        return;
      }
      void syncFromRealtimeMessage(message).catch(() => {
        // Ignore malformed realtime payloads without creating an unhandled rejection.
      });
    });
    viewerController = mountLatexdViewerHost(node, {
      realtime,
      onEvent(event) {
        void syncFromViewer(event);
      }
    });
    const browserFallbackTimer = setTimeout(() => {
      if (previewState.socketPhase !== "open" && !activeFile) {
        void activateBrowserMode();
      }
    }, 900);
    return () => {
      clearTimeout(browserFallbackTimer);
      if (previewSyncTimer) {
        clearTimeout(previewSyncTimer);
        previewSyncTimer = null;
      }
      unsubscribeSocketMessages();
      unsubscribeSocketStatus();
      viewerController?.destroy();
      realtime.destroy();
      viewerController = null;
      apiClient = null;
    };
  };

  async function activateBrowserMode() {
    if (browserMode && activeFile) {
      return;
    }
    browserMode = true;
    availableFiles = ["main.tex"];
    browserEntry = "main.tex";
    activeFile = "main.tex";
    editorText = browserStarterSource;
    browserFiles = { "main.tex": new TextEncoder().encode(browserStarterSource) };
    browserTextFiles = { "main.tex": browserStarterSource };
    lastSavedContent = browserStarterSource;
    editorStatus = "loading";
    editorMessage = "Loading the local WebAssembly compiler…";
    await compileBrowserSource(browserStarterSource);
  }

  function compileBrowserSource(source: string) {
    return compilerChoice === "engine" ? compileWithEngine(source) : compileWithWasi(source);
  }

  async function changeCompiler(choice: BrowserCompilerChoice) {
    if (choice === compilerChoice) return;
    rememberCompilerChoice(choice);
    replaceState(withoutCompilerChoice(new URL(location.href)), {});
    editorSaves.cancel();
    latency.cancel();
    browserCompiler.cancel();
    enginePreview?.dispose();
    enginePreview = null;
    engineFiles = engineCurrent = null;
    compilerChoice = choice;
    await compileBrowserSource(editorText);
  }

  async function openEnginePreview() {
    engineModule ??= await import("$lib/engine-preview.svelte");
    if (compilerChoice !== "engine") throw new DOMException("Another compiler was chosen", "AbortError");
    return enginePreview ??= new engineModule.EnginePreview();
  }

  async function compileWithEngine(source: string) {
    const requestId = ++browserCompileSerial;
    const sourceFile = activeFile || "main.tex";
    latency.submit("wasi", requestId, sourceFile, source);
    previewState.building = true;
    editorStatus = "saving";
    editorMessage = `Compiling ${browserEntry} locally with the TeX engine…`;
    if (source !== browserTextFiles[sourceFile]) {
      browserFiles = { ...browserFiles, [sourceFile]: new TextEncoder().encode(source) };
      browserTextFiles = { ...browserTextFiles, [sourceFile]: source };
    }
    const files = browserFiles;
    const textFiles = browserTextFiles;
    engineCurrent = null;
    try {
      const engine = await openEnginePreview();
      const build = await engine.compile(files, browserEntry);
      if (requestId !== browserCompileSerial) return;
      const previousPages = engine.slots.map(({ page }) => page.page_id);
      engine.show(build);
      engineFiles = engineCurrent = files;
      browserRenderedTextFiles = textFiles;
      browserHoveredSource = null;
      browserSelectedSourceKey = null;
      previewState.currentRev += 1;
      previewState.lastAppliedRev = previewState.currentRev;
      previewState.lastBuildSucceeded = true;
      latency.wasiCommitted(requestId, previousPages, build.pages.map(({ id }) => id));
      lastSavedContent = textFiles[activeFile] ?? source;
      if (editorText === lastSavedContent) {
        editorStatus = "saved";
        // A new worker calls all pages new, but the preview still has the old ones.
        const added = build.pages.filter(({ id }) => !previousPages.includes(id)).length;
        editorMessage = `Compiled locally: ${build.pages.length} page(s), `
          + `${added} new, in ${Math.round(build.engineMs)} ms.`;
      }
      previewState.building = false;
      // While somebody types, the next build would take the new pages away before they
      // are drawn.
      await engine.drawn();
    } catch (error) {
      // An abandoned build is followed by one with the newer text.
      if (requestId !== browserCompileSerial || (error as Error)?.name === "AbortError") return;
      previewState.lastBuildSucceeded = false;
      latency.failed("wasi", requestId);
      editorStatus = "error";
      editorMessage = error instanceof Error ? error.message : "The TeX engine failed.";
    } finally {
      if (requestId === browserCompileSerial) previewState.building = false;
    }
  }

  /** The engine holds something else than the project, for example an abandoned build. */
  function engineNeedsBuild() {
    return compilerChoice === "engine" && engineCurrent !== browserFiles;
  }

  async function downloadEnginePdf() {
    try {
      await enginePreview?.download("latexd-output.pdf");
    } catch (error) {
      editorStatus = "error";
      editorMessage = error instanceof Error ? error.message : "The PDF is not available.";
    }
  }

  function engineSelection(run: { file: string; start: number; end: number } | null) {
    return run && engineModule && engineFiles
      ? engineModule.engineSourceSelection(run.file, run.start, run.end, engineFiles[run.file])
      : null;
  }

  async function compileWithWasi(source: string) {
    const requestId = ++browserCompileSerial;
    const sourceFile = activeFile || "main.tex";
    latency.submit("wasi", requestId, sourceFile, source);
    previewState.building = true;
    editorStatus = "saving";
    const entry = browserEntry;
    editorMessage = `Compiling ${entry} locally with WebAssembly…`;
    try {
      // Preserve unedited input bytes so WASI can diagnose encoding recovery
      // for the entry file just as it does for included files.
      const projectFiles = source === browserTextFiles[sourceFile]
        ? browserFiles
        : { ...browserFiles, [sourceFile]: new TextEncoder().encode(source) };
      const nextTextFiles = { ...browserTextFiles, [sourceFile]: source };
      const result = await browserCompiler.compileProject(projectFiles, entry, requestId);
      if (requestId !== browserCompileSerial) {
        return;
      }
      const nextPdfUrl = URL.createObjectURL(new Blob([result.pdf as BlobPart], {
        type: "application/pdf"
      }));
      const nextAssets = materializeBrowserAssets(
        result.page_artifact.assets,
        result.generatedImages ? { ...projectFiles, ...result.generatedImages } : projectFiles,
        (bytes, mimeType) => URL.createObjectURL(new Blob([bytes as BlobPart], {
          type: mimeType
        }))
      );
      const previousPdfUrl = browserPdfUrl;
      const previousAssetUrls = browserAssetUrls;
      const previousPages = browserPages;
      browserSlots = reconcileBrowserPages(browserSlots, result.page_artifact.pages);
      browserFonts = result.page_artifact.fonts;
      browserBuildMetadata = result.build_metadata;
      browserDiagnostics = [...result.diagnostics, ...nextAssets.diagnostics];
      browserEventCount = result.event_count;
      browserFiles = projectFiles;
      browserTextFiles = nextTextFiles;
      browserRenderedTextFiles = nextTextFiles;
      browserHoveredSource = null;
      browserSelectedSourceKey = null;
      browserPdfUrl = nextPdfUrl;
      browserAssetUrls = nextAssets.urls;
      if (previousPdfUrl) {
        URL.revokeObjectURL(previousPdfUrl);
      }
      revokeBrowserAssetUrls(previousAssetUrls, URL.revokeObjectURL);
      previewState.currentRev += 1;
      previewState.lastAppliedRev = previewState.currentRev;
      previewState.lastBuildSucceeded = true;
      latency.wasiCommitted(
        result.build_metadata.revision,
        previousPages.map((page) => page.page_id),
        browserPages.map((page) => page.page_id)
      );
      lastSavedContent = nextTextFiles[activeFile] ?? source;
      editorStatus = "saved";
      editorMessage = `Compiled locally: ${browserPages.length} page(s), ${result.event_count} render events.`;
      if (previewState.currentRev === 1) {
        await tick();
        performance.mark("latexd:wasi-preview-committed");
      }
    } catch (error) {
      if (requestId !== browserCompileSerial) {
        return;
      }
      previewState.lastBuildSucceeded = false;
      latency.failed("wasi", requestId);
      editorStatus = "error";
      editorMessage = error instanceof Error ? error.message : "WebAssembly compilation failed.";
    } finally {
      if (requestId === browserCompileSerial) {
        previewState.building = false;
      }
    }
  }

  function setBrowserZoom(percent: number) {
    browserZoomPercent = Math.max(50, Math.min(200, Math.round(percent / 10) * 10));
  }

  function handleBrowserSourceHover(source: BrowserSourceProvenance | null) {
    browserHoveredSource = source
      ? resolveBrowserSourceSelection(source, browserRenderedTextFiles)
      : null;
  }

  async function handleBrowserSourceSelect(selection: BrowserSourceSelection | null) {
    if (!selection) {
      return;
    }
    const editableSource = selection.path === activeFile
      ? editorText
      : browserTextFiles[selection.path];
    if (editableSource === undefined) {
      editorMessage = `Preview source ${selection.path} is not available in browser memfs.`;
      return;
    }

    browserSelectedSourceKey = selection.key;
    browserHoveredSource = selection;
    currentFocus = {
      file: selection.path,
      line: selection.line,
      column: selection.column
    };
    if (selection.path !== activeFile) {
      await openFile(selection.path);
    }
    await tick();
    if (editorText === browserRenderedTextFiles[selection.path]) {
      focusEditorRange(
        selection.start_index,
        selection.end_index,
        selection.line,
        selection.column
      );
      editorMessage = `Selected ${selection.path}:${selection.line}:${selection.column} from preview.`;
      return;
    }

    await focusEditorLine(selection.line, selection.column);
    editorMessage = `Preview source ${selection.path} changed after the last successful build.`;
  }

  async function syncFromViewer(event: ViewerEvent) {
    if (event.type === "state-changed") {
      latency.daemonState(event.state);
      const previousRev = previewState.lastAppliedRev;
      previewState.currentRev = event.state.currentRev;
      previewState.lastAppliedRev = event.state.lastAppliedRev;
      previewState.building = event.state.building;
      previewState.lastBuildSucceeded = event.state.lastBuildSucceeded;
      previewState.changedFiles = Array.isArray(event.state.changedFiles)
        ? event.state.changedFiles.slice()
        : [];
      previewState.editorBridgeEnabled = event.state.editorBridgeEnabled === true;
      const snapshotFiles = Object.keys((event.state.sourceFiles ?? {}) as Record<string, unknown>)
        .sort((left, right) => left.localeCompare(right));
      if (snapshotFiles.length > 0) {
        availableFiles = Array.from(new Set([
          ...snapshotFiles,
          ...(activeFile ? [activeFile] : [])
        ])).sort((left, right) => left.localeCompare(right));
        const initialFile = preferredInitialFile(availableFiles);
        if (!activeFile && initialFile) {
          await openFile(initialFile);
          return;
        }
      } else if (availableFiles.length === 0) {
        await refreshAvailableFiles(event.state.lastAppliedRev);
      }
      if (event.state.lastAppliedRev !== previousRev && activeFile) {
        lastEditorSyncKey = "";
        // After a change by another program the preview stays where the reader is.
        if (editorNode === document.activeElement) queuePreviewSyncFromEditor();
      }
      return;
    }
    if (
      event.type !== "source-selected"
      && event.type !== "source-jump-resolved"
      && event.type !== "open-source-resolved"
    ) {
      return;
    }
    const detail = event.detail as any;
    const file =
      detail?.source?.file
      ?? detail?.item?.file
      ?? detail?.response?.file
      ?? "";
    if (!file) {
      return;
    }
    const line =
      typeof detail?.source?.startLine === "number"
        ? detail.source.startLine
        : typeof detail?.line === "number"
          ? detail.line
          : typeof detail?.item?.start_line === "number"
            ? detail.item.start_line
            : 1;
    const column =
      typeof detail?.source?.startColumn === "number"
        ? detail.source.startColumn
        : typeof detail?.column === "number"
          ? detail.column
          : 1;
    const focus = {
      file,
      line: Math.max(1, Math.round(line)),
      column: Math.max(1, Math.round(column))
    };
    currentFocus = focus;
    if (editorNode === document.activeElement) {
      return;
    }
    if (activeFile === file && editorText.length > 0) {
      await focusEditorLine(focus.line, focus.column);
      return;
    }
    await openFile(file, focus);
  }

  async function syncFromRealtimeMessage(message: LatexdServerMessage) {
    if (
      message.type === "preview_committed"
      || viewerController?.getState()?.atomicPreview
    ) {
      // The core validates the base revision and publishes the complete source
      // snapshot through state-changed. Applying raw frames here could expose a
      // rejected commit, a legacy frame, or an obsolete build completion first.
      return;
    }
    if (message.type === "build_started") {
      previewState.currentRev = Math.max(previewState.currentRev, message.rev);
      previewState.building = true;
      previewState.changedFiles = Array.isArray(message.changed_files)
        ? message.changed_files.slice()
        : [];
      return;
    }
    if (message.type === "full_pdf_ready") {
      previewState.currentRev = Math.max(previewState.currentRev, message.rev);
      previewState.lastAppliedRev = Math.max(previewState.lastAppliedRev, message.rev);
      return;
    }
    if (message.type === "source_snapshot") {
      if (!Array.isArray(message.files)) {
        return;
      }
      const snapshotFiles = message.files
        .map((entry) => entry.file)
        .filter((file) => typeof file === "string" && file.length > 0)
        .sort((left, right) => left.localeCompare(right));
      if (snapshotFiles.length === 0) {
        return;
      }
      availableFiles = Array.from(new Set([
        ...snapshotFiles,
        ...(activeFile ? [activeFile] : [])
      ])).sort((left, right) => left.localeCompare(right));
      return;
    }
    if (message.type === "build_finished") {
      previewState.currentRev = Math.max(previewState.currentRev, message.rev);
      previewState.building = false;
      previewState.lastBuildSucceeded = message.success;
    }
  }

  async function refreshAvailableFiles(rev: number) {
    if (!apiClient) {
      return;
    }
    try {
      const response = await apiClient.fetchSourceFiles({ rev });
      availableFiles = Array.from(new Set([
        ...response.files,
        ...availableFiles,
        ...(activeFile ? [activeFile] : [])
      ])).sort((left, right) => left.localeCompare(right));
      const initialFile = preferredInitialFile(availableFiles);
      if (!activeFile && initialFile) {
        await openFile(initialFile);
      }
    } catch (error) {
      if (availableFiles.length === 0) {
        editorStatus = "error";
        editorMessage = error instanceof Error
          ? error.message
          : "Failed to discover editable source files.";
      }
    }
  }

  async function openFile(file: string, focus: EditorFocus | null = null) {
    if (browserMode) {
      if (!file || file === activeFile) {
        return;
      }
      if (activeFile) {
        // Capture the outgoing file before switching without waiting for WASI.
        void editorSaves.flush();
        latency.cancel();
        if (editorText !== browserTextFiles[activeFile]) {
          browserTextFiles = { ...browserTextFiles, [activeFile]: editorText };
          browserFiles = {
            ...browserFiles,
            [activeFile]: new TextEncoder().encode(editorText)
          };
        }
      }
      activeFile = file;
      editorText = browserTextFiles[file] ?? "";
      lastSavedContent = editorText;
      editorStatus = "ready";
      editorMessage = `Editing ${file} in browser memfs`;
      return;
    }
    if (!apiClient || !file) {
      return;
    }
    if (activeFile && activeFile !== file) {
      await editorSaves.flush();
      latency.cancel();
    }
    const requestId = ++loadSerial;
    editorStatus = "loading";
    editorMessage = `Loading ${file}…`;
    const currentRev = previewState.lastAppliedRev;
    const cachedSourceFiles = viewerController?.getState()?.sourceFiles as
      | Record<string, { rev: number; content: string }>
      | undefined;
    const cached = cachedSourceFiles?.[file];
    try {
      const content = cached && cached.rev === currentRev
        ? cached.content
        : (await apiClient.fetchSourceFile({ rev: currentRev, file })).content;
      if (requestId !== loadSerial) {
        return;
      }
      availableFiles = Array.from(new Set([
        ...availableFiles,
        file
      ])).sort((left, right) => left.localeCompare(right));
      activeFile = file;
      editorText = content;
      lastSavedContent = content;
      lastEditorSyncKey = "";
      editorStatus = "ready";
      editorMessage = `Editing ${file}`;
      const nextFocus = focus ?? (currentFocus?.file === file ? currentFocus : null);
      if (nextFocus) {
        currentFocus = nextFocus;
        await tick();
        await focusEditorLine(nextFocus.line, nextFocus.column);
      }
    } catch (error) {
      if (requestId !== loadSerial) {
        return;
      }
      editorStatus = "error";
      editorMessage = error instanceof Error
        ? error.message
        : `Failed to load ${file}.`;
    }
  }

  async function saveEditor() {
    if (browserMode) {
      if (editorText !== lastSavedContent || engineNeedsBuild()) {
        await compileBrowserSource(editorText);
      }
      return;
    }
    if (!apiClient || !activeFile || editorText === lastSavedContent) {
      latency.cancel("unchanged");
      if (activeFile && editorStatus === "dirty") {
        editorStatus = "ready";
        editorMessage = `Editing ${activeFile}`;
      }
      return;
    }
    const requestId = ++saveSerial;
    const sentContent = editorText;
    latency.submit("daemon", requestId, activeFile, sentContent, previewState.currentRev);
    editorStatus = "saving";
    editorMessage = `Saving ${activeFile}…`;
    try {
      const response = await apiClient.updateSourceFile({
        file: activeFile,
        content: sentContent
      });
      if (requestId !== saveSerial) {
        return;
      }
      lastSavedContent = sentContent;
      if (editorText !== sentContent) {
        editorStatus = "dirty";
        editorMessage = `Unsaved edits in ${activeFile}`;
        return;
      }
      editorStatus = "saved";
      editorMessage = `Saved ${response.file}. Waiting for the next preview revision…`;
    } catch (error) {
      if (requestId !== saveSerial) {
        return;
      }
      latency.failed("daemon", requestId);
      editorStatus = "error";
      editorMessage = error instanceof Error
        ? error.message
        : `Failed to save ${activeFile}.`;
    }
  }

  function handleEditorInput(event: Event & { currentTarget: HTMLTextAreaElement }) {
    if (!activeFile) {
      return;
    }
    latency.input(activeFile, event.timeStamp);
    if (document.hidden) latency.cancel("notVisible");
    const interrupting = browserMode && previewState.building;
    if (interrupting && compilerChoice === "engine") {
      // The session of the engine must live on, so its build ends by itself.
      enginePreview?.supersede();
    } else if (interrupting) {
      browserCompileSerial += 1;
      browserCompiler.supersede();
      previewState.building = false;
    }
    // Undo during a PUT must restore the previous content *after* it succeeds.
    const writeInFlight = browserMode ? engineNeedsBuild() : editorSaves.busy;
    if (!writeInFlight && event.currentTarget.value === lastSavedContent) {
      editorSaves.cancel();
      latency.cancel("unchanged");
      editorStatus = "ready";
      editorMessage = `Editing ${activeFile}`;
      return;
    }
    editorStatus = "dirty";
    editorMessage = `Unsaved edits in ${activeFile}`;
    const composing = event instanceof InputEvent && event.isComposing;
    editorSaves.schedule(browserMode && !interrupting && !composing);
    if (!browserMode) queuePreviewSyncFromEditor();
  }

  async function loadBrowserProject(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const selected = Array.from(input.files ?? []);
    if (selected.length === 0) {
      return;
    }
    editorStatus = "loading";
    editorMessage = `Loading ${selected.length} project files into memfs…`;
    const nextFiles: Record<string, Uint8Array> = {};
    const nextTextFiles: Record<string, string> = {};
    for (const file of selected) {
      const relativePath = (file as File & { webkitRelativePath?: string }).webkitRelativePath
        || file.name;
      const path = relativePath.split("/").slice(relativePath.includes("/") ? 1 : 0).join("/");
      const bytes = new Uint8Array(await file.arrayBuffer());
      nextFiles[path] = bytes;
      if (/\.(tex|sty|cls|cfg|def|bbl|bib|mf)$/i.test(path)) {
        nextTextFiles[path] = decodeBrowserSource(bytes);
      }
    }
    const sourceFiles = Object.keys(nextTextFiles).sort((left, right) => left.localeCompare(right));
    const entry = initialBrowserEntry(nextTextFiles);
    if (!entry) {
      editorStatus = "error";
      editorMessage = "The selected project does not contain a TeX entry file.";
      return;
    }
    latency.cancel();
    editorSaves.cancel();
    browserFiles = nextFiles;
    browserTextFiles = nextTextFiles;
    availableFiles = sourceFiles;
    browserEntry = entry;
    activeFile = entry;
    editorText = nextTextFiles[entry];
    lastSavedContent = editorText;
    enginePreview?.startAfresh();
    await compileBrowserSource(editorText);
    input.value = "";
  }

  async function changeBrowserEntry(entry: string) {
    if (entry === browserEntry || !browserEntries.includes(entry)) return;
    editorSaves.cancel();
    latency.cancel();
    browserEntry = entry;
    await compileBrowserSource(editorText);
  }

  async function focusEditorLine(line: number, column = 1) {
    if (!editorNode) {
      return;
    }
    const targetLine = Math.max(1, Math.round(line));
    const targetColumn = Math.max(1, Math.round(column));
    const lines = editorText.split("\n");
    const clampedLine = Math.min(targetLine, Math.max(1, lines.length));
    let caret = 0;
    for (let index = 0; index < clampedLine - 1; index += 1) {
      caret += lines[index].length + 1;
    }
    caret += Math.min(lines[clampedLine - 1]?.length ?? 0, targetColumn - 1);
    focusEditorRange(caret, caret, clampedLine, targetColumn);
  }

  function focusEditorRange(
    startIndex: number,
    endIndex: number,
    line: number,
    column: number
  ) {
    if (!editorNode) {
      return;
    }
    const clampedStart = Math.max(0, Math.min(editorText.length, startIndex));
    const clampedEnd = Math.max(clampedStart, Math.min(editorText.length, endIndex));
    const targetLine = Math.max(1, Math.round(line));
    const targetColumn = Math.max(1, Math.round(column));
    suppressEditorSyncUntil = Date.now() + 200;
    lastEditorSyncKey = focusKeyForPosition(activeFile, targetLine, targetColumn);
    const pageScrollX = window.scrollX;
    const pageScrollY = window.scrollY;
    editorNode.focus({ preventScroll: true });
    editorNode.setSelectionRange(clampedStart, clampedEnd);
    const computedLineHeight = Number.parseFloat(window.getComputedStyle(editorNode).lineHeight);
    const lineHeight = Number.isFinite(computedLineHeight) ? computedLineHeight : 22;
    editorNode.scrollTop = Math.max(0, (targetLine - 2) * lineHeight);
    window.scrollTo(pageScrollX, pageScrollY);
  }

  function handleEditorCaretActivity() {
    queuePreviewSyncFromEditor();
  }

  function queuePreviewSyncFromEditor() {
    if (previewSyncTimer) {
      clearTimeout(previewSyncTimer);
    }
    previewSyncTimer = setTimeout(() => {
      void syncEditorSelectionToPreview();
    }, 90);
  }

  async function syncEditorSelectionToPreview() {
    if (!viewerController || !editorNode || !activeFile) {
      return;
    }
    if (Date.now() < suppressEditorSyncUntil) {
      return;
    }
    const caret = Math.max(
      0,
      Math.min(editorText.length, editorNode.selectionStart ?? 0)
    );
    let line = 1;
    let column = 1;
    for (let index = 0; index < caret; index += 1) {
      if (editorText[index] === "\n") {
        line += 1;
        column = 1;
      } else {
        column += 1;
      }
    }
    const nextSyncKey = focusKeyForPosition(activeFile, line, column);
    if (nextSyncKey === lastEditorSyncKey) {
      return;
    }
    lastEditorSyncKey = nextSyncKey;
    currentFocus = { file: activeFile, line, column };
    try {
      await viewerController.jumpToSource({
        file: activeFile,
        line,
        column
      });
    } catch {
      // Keep typing responsive even when the preview revision is temporarily behind.
    }
  }
</script>

<svelte:head>
  <title>latexd studio</title>
  {#if browserOnly}
    <link rel="preload" as="fetch" href={compilerUrl} crossorigin="anonymous" />
  {/if}
</svelte:head>

{#snippet hoveredSource()}
  {#if browserHoveredSource}
    <span data-browser-source-hover>
      {browserHoveredSource.path}:{browserHoveredSource.line}:{browserHoveredSource.column}
    </span>
  {/if}
{/snippet}

{#snippet zoomControls()}
  <div class="browser-preview__zoom" role="group" aria-label="Preview zoom">
    <button
      type="button"
      aria-label="Zoom out"
      disabled={browserZoomPercent <= 50}
      onclick={() => setBrowserZoom(browserZoomPercent - 10)}
    >−</button>
    <button
      type="button"
      aria-label="Reset zoom"
      onclick={() => setBrowserZoom(100)}
    >{browserZoomPercent}%</button>
    <button
      type="button"
      aria-label="Zoom in"
      disabled={browserZoomPercent >= 200}
      onclick={() => setBrowserZoom(browserZoomPercent + 10)}
    >+</button>
  </div>
{/snippet}

{#snippet diagnosticList(diagnostics: string[])}
  {#if diagnostics.length > 0}
    <details class="browser-diagnostics">
      <summary>Compiler diagnostics</summary>
      {#each diagnostics as diagnostic}
        <p>{diagnostic}</p>
      {/each}
    </details>
  {/if}
{/snippet}

<div class="studio-shell">
  <section class="studio-hero">
    <div class="studio-hero__intro">
      <p class="studio-hero__eyebrow">Latex Live Desk</p>
      <p class="studio-hero__summary">
        Live editor and preview for the current `latexd` workspace.
      </p>
    </div>
    <div class="studio-hero__chips">
      <span class="chip">rev {previewState.currentRev}</span>
      <span class="chip">applied {previewState.lastAppliedRev}</span>
      <span class:chip-active={previewState.building} class="chip">
        {previewState.building ? "building" : "idle"}
      </span>
      <span
        class:chip-good={previewState.lastBuildSucceeded === true}
        class:chip-bad={previewState.lastBuildSucceeded === false}
        class="chip"
      >
        {previewState.lastBuildSucceeded === null
          ? "waiting"
          : previewState.lastBuildSucceeded
            ? "last build ok"
            : "last build failed"}
      </span>
      <span class="chip">
        {browserMode
          ? "local WASM compiler"
          : previewState.editorBridgeEnabled
            ? "external editor bridge on"
            : "in-app editor active"}
      </span>
      <span
        class:chip-good={previewState.socketPhase === "open"}
        class:chip-bad={previewState.socketPhase === "closed"}
        class="chip"
      >
        socket {previewState.socketPhase}
      </span>
    </div>
  </section>

  <div class="workspace-grid">
    <section class="editor-panel">
      <div class="panel-header">
        <div>
          <p class="panel-header__label">Workspace editor</p>
          <h2>{activeFile || "No source file selected yet"}</h2>
        </div>
        <button
          type="button"
          class="save-button"
          disabled={!activeFile || editorStatus === "saving" || editorText === lastSavedContent}
          onclick={() => void editorSaves.flush()}
        >
          Save now
        </button>
      </div>

      <div class="editor-toolbar">
        {#if browserOnly}
          <label class="field">
            <span>Compiler</span>
            <select
              value={compilerChoice}
              onchange={(event) => void changeCompiler(event.currentTarget.value as BrowserCompilerChoice)}
            >
              <option value="wasi">latexd-wasi</option>
              <option value="engine">TeX engine (experiment)</option>
            </select>
          </label>
        {/if}
        {#if browserMode}
          <label class="project-button">
            Open project directory
            <input type="file" multiple webkitdirectory onchange={loadBrowserProject} />
          </label>
          {#if browserEntries.length > 1}
            <label class="field">
              <span>Compile from</span>
              <select
                value={browserEntry}
                onchange={(event) => void changeBrowserEntry((event.currentTarget as HTMLSelectElement).value)}
              >
                {#each browserEntries as file (file)}
                  <option value={file}>{file}</option>
                {/each}
              </select>
            </label>
          {/if}
        {/if}
        <label class="field">
          <span>LaTeX file</span>
          <select
            value={activeFile}
            disabled={availableFiles.length === 0}
            onchange={(event) => void openFile((event.currentTarget as HTMLSelectElement).value)}
          >
            {#if availableFiles.length === 0}
              <option value="">Waiting for files…</option>
            {/if}
            {#each availableFiles as file (file)}
              <option value={file}>{file}</option>
            {/each}
          </select>
        </label>
        <div class="editor-status">
          <span class={`editor-status__badge editor-status__badge--${editorStatus}`}>{editorStatus}</span>
          <p>{editorMessage}</p>
        </div>
      </div>

      {#if previewState.changedFiles.length > 0}
        <div class="changed-files">
          <p class="changed-files__label">Latest rebuild input set</p>
          <ul>
            {#each previewState.changedFiles as file (file)}
              <li>{file}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if activeFile}
        <div class="editor-paper">
          <textarea
            bind:this={editorNode}
            bind:value={editorText}
            class="editor-textarea"
            autocapitalize="off"
            autocomplete="off"
            placeholder="Type LaTeX here…"
            spellcheck="false"
            oninput={handleEditorInput}
            onmouseup={handleEditorCaretActivity}
            onselect={handleEditorCaretActivity}
          ></textarea>
        </div>
      {:else}
        <div class="editor-empty">
          <p>latexd has not exposed an editable source file yet.</p>
          <p>The editor will attach as soon as the first file list arrives.</p>
        </div>
      {/if}
    </section>

    <section class="preview-panel" bind:this={previewPanel}>
      <div class="panel-header">
        <div>
          <p class="panel-header__label">Preview workspace</p>
          <h2>Incremental browser viewer</h2>
        </div>
        {#if currentFocus}
          <p class="preview-focus">
            Following {currentFocus.file}:{currentFocus.line}
          </p>
        {/if}
      </div>

      {#if browserMode && compilerChoice === "engine"}
        <div
          class="browser-preview"
          aria-label="TeX engine document preview"
          data-build-revision={enginePreview?.revision}
          data-page-ids={enginePreview?.slots.map(({ page }) => page.page_id).join(",")}
          data-zoom-percent={browserZoomPercent}
        >
          <div class="browser-preview__meta">
            <span>{enginePreview?.slots.length ?? 0} page(s)</span>
            <span>{enginePreview?.build?.passes ?? 0} run(s)</span>
            <span>{enginePreview?.diagnostics.length ?? 0} diagnostics</span>
            {@render hoveredSource()}
            {#if enginePreview?.build}
              <button type="button" onclick={() => void downloadEnginePdf()}>Download PDF</button>
            {/if}
          </div>
          <div class="browser-preview__controls">
            {@render zoomControls()}
          </div>
          {#if engineModule && enginePreview}
            {@const { EnginePage } = engineModule}
            <div class="browser-display-document" aria-label="Pages of the TeX engine">
              {#each enginePreview.slots as slot, index (slot.key)}
                <EnginePage
                  page={slot.page}
                  pageNumber={index + 1}
                  revision={enginePreview.revision}
                  release={enginePreview.slots.length > 16}
                  observePage={observeBrowserPage}
                  zoom={browserZoomPercent / 100}
                  draw={enginePreview.draw}
                  sourceMap={enginePreview.sourceMap}
                  onSourceHover={(run) => { browserHoveredSource = engineSelection(run); }}
                  onSourceSelect={(run) => void handleBrowserSourceSelect(engineSelection(run))}
                />
              {/each}
            </div>
            {@render diagnosticList(enginePreview.diagnostics)}
          {/if}
        </div>
      {:else if browserMode}
        <div
          class="browser-preview"
          aria-label="WebAssembly document preview"
          data-build-revision={browserBuildMetadata?.revision}
          data-compile-mode={browserBuildMetadata?.compile_mode}
          data-page-ids={browserPages.map((page) => page.page_id).join(",")}
          data-page-hashes={browserPages.map((page) => page.content_hash).join(",")}
          data-page-sizes={browserPages.map((page) => `${page.width_pt}x${page.height_pt}`).join(",")}
          data-zoom-percent={browserZoomPercent}
        >
          <div class="browser-preview__meta">
            <span>{browserPages.length} page(s)</span>
            <span>{browserEventCount} events</span>
            <span>{browserDiagnostics.length} diagnostics</span>
            <span>{browserTextFallbackCount} CSS text fallback(s)</span>
            {@render hoveredSource()}
            {#if browserPdfUrl}
              <a href={browserPdfUrl} download="latexd-output.pdf">Download PDF</a>
            {/if}
          </div>
          <div class="browser-preview__controls">
            <div class="browser-preview__modes" role="group" aria-label="Preview mode">
              <button
                type="button"
                aria-pressed={browserPreviewMode === "display_list"}
                onclick={() => browserPreviewMode = "display_list"}
              >Fast preview</button>
              <button
                type="button"
                aria-pressed={browserPreviewMode === "pdf"}
                onclick={() => browserPreviewMode = "pdf"}
              >PDF output</button>
            </div>
            {#if browserPreviewMode === "display_list"}
              {@render zoomControls()}
            {/if}
          </div>
          {#if browserPreviewMode === "display_list"}
            <div class="browser-display-document" aria-label="Compiler display-list pages">
              {#each browserSlots as slot, index (slot.key)}
                <DisplayListPage
                  page={slot.page}
                  pageNumber={index + 1}
                  observePage={browserSlots.length > 16 ? observeBrowserPage : undefined}
                  assetUrls={browserAssetUrls}
                  fonts={browserFonts}
                  zoom={browserZoomPercent / 100}
                  activeSourceKey={browserActiveSourceKey}
                  onSourceHover={handleBrowserSourceHover}
                  onSourceSelect={(source) => void handleBrowserSourceSelect(
                    resolveBrowserSourceSelection(source, browserRenderedTextFiles)
                  )}
                />
              {/each}
            </div>
          {:else if browserPdfUrl}
            <iframe
              class="browser-pdf-preview"
              title="Compiled PDF preview"
              src={browserPdfUrl}
            ></iframe>
          {/if}
          {@render diagnosticList(browserDiagnostics)}
        </div>
      {:else}
        <div class="viewer-frame" {@attach mountWorkspace}></div>
      {/if}
    </section>
  </div>
</div>

<style>
  :global(html),
  :global(body) {
    height: 100%;
    margin: 0;
  }

  :global(body) {
    color: #f8f2e5;
  }

  .studio-shell {
    box-sizing: border-box;
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    gap: 1.25rem;
    min-height: 100dvh;
    padding: 2rem;
    background:
      radial-gradient(circle at top left, rgba(249, 203, 92, 0.16), transparent 32%),
      radial-gradient(circle at top right, rgba(132, 191, 255, 0.14), transparent 28%),
      linear-gradient(180deg, #14213d 0%, #0e172a 48%, #111827 100%);
  }

  .studio-hero {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 1rem;
    max-width: 72rem;
    width: 100%;
    margin: 0 auto;
  }

  .studio-hero__intro {
    display: grid;
    gap: 0.35rem;
  }

  .studio-hero__eyebrow,
  .panel-header__label,
  .changed-files__label {
    margin: 0 0 0.45rem;
    font-size: 0.72rem;
    font-weight: 700;
    letter-spacing: 0.16em;
    text-transform: uppercase;
    color: #f7c873;
  }

  h2 {
    margin: 0;
    font-family: "Iowan Old Style", "Palatino Linotype", "Book Antiqua", Georgia, serif;
  }

  .studio-hero__summary {
    margin: 0;
    font-size: 0.95rem;
    line-height: 1.5;
    color: rgba(248, 242, 229, 0.82);
  }

  .studio-hero__chips {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 0.65rem;
  }

  .chip {
    padding: 0.55rem 0.9rem;
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 999px;
    background: rgba(8, 15, 29, 0.46);
    color: rgba(248, 242, 229, 0.92);
    font-size: 0.86rem;
  }

  .chip-active {
    border-color: rgba(247, 200, 115, 0.7);
    box-shadow: 0 0 0 1px rgba(247, 200, 115, 0.2) inset;
  }

  .chip-good {
    border-color: rgba(74, 222, 128, 0.7);
  }

  .chip-bad {
    border-color: rgba(248, 113, 113, 0.7);
  }

  .workspace-grid {
    display: grid;
    grid-template-columns: minmax(22rem, 28rem) minmax(0, 1fr);
    gap: 1.25rem;
    max-width: 92rem;
    margin: 0 auto;
    width: 100%;
    min-height: 0;
  }

  .editor-panel,
  .preview-panel {
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 1rem;
    overflow: hidden;
    min-height: 0;
    padding: 1.1rem;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 1.5rem;
    background: rgba(7, 12, 24, 0.62);
    backdrop-filter: blur(18px);
    box-shadow: 0 24px 80px rgba(0, 0, 0, 0.28);
  }

  .panel-header {
    display: flex;
    justify-content: space-between;
    gap: 1rem;
    align-items: flex-start;
  }

  .panel-header h2 {
    font-size: 1.55rem;
    line-height: 1.05;
  }

  .save-button {
    border: 0;
    border-radius: 999px;
    padding: 0.75rem 1rem;
    background: linear-gradient(135deg, #f7c873, #f59e0b);
    color: #1b2438;
    font-weight: 700;
    cursor: pointer;
  }

  .save-button:disabled {
    cursor: not-allowed;
    opacity: 0.45;
  }

  .editor-toolbar {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 0.9rem;
  }

  .field {
    display: grid;
    gap: 0.45rem;
  }

  .project-button {
    display: inline-flex;
    justify-content: center;
    padding: 0.72rem 0.9rem;
    border: 1px solid rgba(247, 200, 115, 0.5);
    border-radius: 0.9rem;
    color: #f7c873;
    cursor: pointer;
    font-size: 0.83rem;
  }

  .project-button input {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }

  .field span {
    font-size: 0.83rem;
    color: rgba(248, 242, 229, 0.72);
  }

  .field select {
    border: 1px solid rgba(255, 255, 255, 0.16);
    border-radius: 0.9rem;
    padding: 0.8rem 0.9rem;
    background: rgba(255, 255, 255, 0.06);
    color: inherit;
    font: inherit;
  }

  .editor-status {
    display: grid;
    gap: 0.35rem;
    padding: 0.8rem 0.95rem;
    border-radius: 1rem;
    background: rgba(255, 255, 255, 0.05);
  }

  .editor-status p,
  .preview-focus,
  .editor-empty p {
    margin: 0;
    color: rgba(248, 242, 229, 0.8);
  }

  .editor-status__badge {
    justify-self: start;
    padding: 0.25rem 0.55rem;
    border-radius: 999px;
    font-size: 0.72rem;
    text-transform: uppercase;
    letter-spacing: 0.08em;
    border: 1px solid rgba(255, 255, 255, 0.12);
  }

  .editor-status__badge--ready,
  .editor-status__badge--saved {
    border-color: rgba(74, 222, 128, 0.55);
    color: #bbf7d0;
  }

  .editor-status__badge--dirty,
  .editor-status__badge--saving,
  .editor-status__badge--loading {
    border-color: rgba(247, 200, 115, 0.6);
    color: #fde68a;
  }

  .editor-status__badge--error {
    border-color: rgba(248, 113, 113, 0.6);
    color: #fecaca;
  }

  .editor-status__badge--idle {
    color: rgba(248, 242, 229, 0.7);
  }

  .changed-files {
    padding: 0.9rem 1rem;
    border-radius: 1rem;
    background: rgba(15, 23, 42, 0.52);
  }

  .changed-files ul {
    display: flex;
    flex-wrap: wrap;
    gap: 0.55rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .changed-files li {
    padding: 0.35rem 0.65rem;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.06);
    font-size: 0.83rem;
    color: rgba(248, 242, 229, 0.85);
  }

  .editor-paper {
    box-sizing: border-box;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    padding: 1rem;
    border-radius: 1.4rem;
    background:
      linear-gradient(180deg, rgba(255, 250, 240, 0.98), rgba(247, 241, 228, 0.96)),
      repeating-linear-gradient(
        180deg,
        rgba(181, 163, 134, 0.08) 0,
        rgba(181, 163, 134, 0.08) 1px,
        transparent 1px,
        transparent 2rem
      );
  }

  .editor-textarea {
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    min-height: 0;
    border: 0;
    background: transparent;
    color: #312317;
    overflow: auto;
    resize: none;
    font: 1rem/1.7 "Cascadia Code", "JetBrains Mono", "SFMono-Regular", Menlo, Consolas, monospace;
    outline: none;
    tab-size: 2;
  }

  .editor-empty {
    display: grid;
    place-items: center;
    min-height: 24rem;
    border: 1px dashed rgba(255, 255, 255, 0.16);
    border-radius: 1.4rem;
    padding: 1rem;
    text-align: center;
  }

  .preview-panel {
    min-height: 0;
    border-color: rgba(15, 23, 42, 0.08);
    background: white;
    box-shadow: 0 18px 48px rgba(15, 23, 42, 0.1);
    color: #111827;
  }

  .viewer-frame {
    box-sizing: border-box;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    border-radius: 1.25rem;
    background: white;
  }

  .browser-preview {
    display: grid;
    /* Replacing source runs must not anchor the viewport to a stale glyph. */
    overflow-anchor: none;
    /* The document width is independent of toolbar text. */
    grid-template-columns: minmax(0, 1fr);
    justify-items: center;
    flex: 1;
    gap: 1.25rem;
    overflow: auto;
    min-height: 0;
    padding: 1rem;
    border-radius: 1rem;
    background: #cbd1d8;
  }

  .browser-preview__meta {
    position: sticky;
    box-sizing: border-box;
    max-width: 100%;
    flex-wrap: wrap;
    justify-content: center;
    overflow-wrap: anywhere;
    top: 0;
    z-index: 1;
    display: flex;
    gap: 0.75rem;
    padding: 0.55rem 0.8rem;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.88);
    color: #f8f2e5;
    font-size: 0.75rem;
    backdrop-filter: blur(12px);
  }

  /* Showing the hovered source must not shift the link under the pointer. */
  .browser-preview__meta [data-browser-source-hover] {
    position: absolute;
    top: calc(100% + 0.25rem);
    right: 0;
    max-width: 100%;
    box-sizing: border-box;
    padding: 0.4rem 0.8rem;
    border-radius: 0.5rem;
    background: rgba(15, 23, 42, 0.9);
    pointer-events: none;
  }

  .browser-preview__meta a,
  .browser-preview__meta button {
    color: #f7c873;
  }

  .browser-preview__meta button {
    border: 0;
    padding: 0;
    background: none;
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }

  .browser-preview__modes {
    display: inline-flex;
    gap: 0.2rem;
    padding: 0.25rem;
    border: 1px solid rgba(44, 34, 24, 0.22);
    border-radius: 999px;
    background: rgba(255, 254, 249, 0.88);
    box-shadow: 0 8px 24px rgba(20, 16, 12, 0.12);
  }

  .browser-preview__controls {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 0.65rem;
  }

  .browser-preview__modes button {
    border: 0;
    border-radius: 999px;
    padding: 0.45rem 0.8rem;
    color: #554536;
    background: transparent;
    font: 700 0.78rem/1 "Source Sans 3", sans-serif;
    cursor: pointer;
  }

  .browser-preview__modes button[aria-pressed="true"] {
    color: #fffaf0;
    background: #7b3f1f;
  }

  .browser-preview__zoom {
    display: inline-grid;
    grid-template-columns: 2rem 3.7rem 2rem;
    gap: 0.2rem;
    padding: 0.25rem;
    border: 1px solid rgba(44, 34, 24, 0.22);
    border-radius: 999px;
    background: rgba(255, 254, 249, 0.88);
    box-shadow: 0 8px 24px rgba(20, 16, 12, 0.12);
  }

  .browser-preview__zoom button {
    border: 0;
    border-radius: 999px;
    padding: 0.45rem 0.3rem;
    color: #554536;
    background: transparent;
    font: 700 0.78rem/1 "Source Sans 3", sans-serif;
    cursor: pointer;
  }

  .browser-preview__zoom button:nth-child(2) {
    color: #fffaf0;
    background: #7b3f1f;
  }

  .browser-preview__zoom button:disabled {
    cursor: not-allowed;
    opacity: 0.35;
  }

  .browser-display-document {
    display: grid;
    justify-items: stretch;
    width: 100%;
    gap: 1.5rem;
    padding-bottom: 1rem;
  }

  .browser-pdf-preview {
    box-sizing: border-box;
    width: 100%;
    min-height: 48rem;
    border: 0;
    border-radius: 0.8rem;
    background: white;
    box-shadow: 0 12px 36px rgba(15, 23, 42, 0.24);
  }

  .browser-diagnostics {
    width: min(100%, 46rem);
    color: #111827;
  }

  .preview-panel .preview-focus {
    color: #64748b;
  }

  @media (min-width: 981px) {
    :global(body) {
      overflow: hidden;
    }

    .studio-shell {
      height: 100dvh;
    }

    .workspace-grid {
      height: 100%;
    }

    .editor-panel,
    .preview-panel {
      height: 100%;
    }
  }

  @media (max-width: 980px) {
    .studio-shell {
      padding: 1rem;
      grid-template-rows: auto;
    }

    .studio-hero {
      flex-direction: column;
    }

    .studio-hero__chips {
      justify-content: flex-start;
    }

    .workspace-grid {
      grid-template-columns: 1fr;
      height: auto;
    }

    .editor-panel,
    .preview-panel {
      min-height: auto;
    }

    .viewer-frame {
      min-height: 30rem;
    }

    .editor-paper {
      min-height: 24rem;
    }
  }
</style>
