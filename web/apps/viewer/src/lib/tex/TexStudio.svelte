<script lang="ts">
  import { onMount, tick } from "svelte";
  import { unpack, withoutCommonFolder, zip } from "./archive.ts";
  import { TexClient } from "./client.ts";
  import type { TexMessage } from "./engine.ts";
  import exampleBibliography from "./example/references.bib?raw";
  import exampleDocument from "./example/main.tex?raw";
  import { discover, isTexProgram, PROGRAMS, programOf, type Discovered, type TexProgram } from "./programs.ts";
  import { decode, encode, entriesOf, isEditable, isIgnored } from "./project.ts";
  import type { TexPreview, TexResult } from "./protocol.ts";
  import TexEditor from "./TexEditor.svelte";
  import TexPages from "./TexPages.svelte";

  let { assets }: { assets: string } = $props();

  /** Builds start this long after a key, so that a word is not built letter by letter. */
  const PAUSE_MS = 90;
  /** Half-typed commands are errors. They are shown when nobody continues to type. */
  const ERROR_PAUSE_MS = 700;

  let files = $state.raw<Record<string, Uint8Array>>({});
  let entry = $state("main.tex");
  let entries = $state.raw<string[]>([]);
  let active = $state("main.tex");
  let opened = $state.raw({ text: "", latin1: false });
  let isExample = $state(true);
  /** Null follows what the document says. */
  let choice = $state<TexProgram | null>(null);
  let pane = $state<"source" | "pages">("source");
  let zoom = $state(1);
  let editor = $state<TexEditor | null>(null);
  let pages = $state<TexPages | null>(null);

  let building = $state(true);
  let fetching = $state(false);
  let dragging = $state(false);
  /** Changes to the files of the user are only in this tab. */
  let unsaved = $state(false);
  let progress = $state<{ loaded: number; total: number } | null>(null);
  let result = $state.raw<TexResult | null>(null);
  let preview = $state.raw<TexPreview | null>(null);
  let failure = $state("");
  /** Milliseconds until the last change could be seen, and until all pages were up to date. */
  let shownAfter = $state<number | null>(null);
  let doneAfter = $state<number | null>(null);

  let client: TexClient;
  let changedAt = 0;
  /** Whether the pages show the last change. */
  let current = $state(false);
  let discovered = $state.raw<Discovered | null>(null);
  let edited: { file: string; line: number } | null = null;
  let pause: ReturnType<typeof setTimeout> | undefined;
  let errorPause: ReturnType<typeof setTimeout> | undefined;
  let serial = 0;
  /** Counts the documents that were opened. */
  let documents = 0;

  const names = $derived(Object.keys(files).filter(isEditable).sort((left, right) => left.localeCompare(right)));
  const errors = $derived(result?.messages.filter(({ severity }) => severity === "error") ?? []);
  const warnings = $derived(result?.messages.filter(({ severity }) => severity === "warning") ?? []);
  const errorLines = $derived(errors.flatMap(({ file, line }) => (file === active && line ? [line] : [])));
  const wanted = $derived(files[entry] ? programOf(files, entry, discovered) : "pdflatex");
  const program = $derived(choice ?? wanted);
  const title = $derived(entry.replace(/^.*\/|\.[^.]*$/g, ""));
  const pdfUrl = $derived(result?.pdf
    ? URL.createObjectURL(new Blob([result.pdf as BlobPart], { type: "application/pdf" }))
    : "");
  const status = $derived.by(() => {
    if (failure) {
      return failure;
    }
    if (building && current && preview) {
      return shownAfter === null ? "Typesetting the other pages…"
        : `Updated in ${seconds(shownAfter)}. Typesetting the other pages…`;
    }
    if (!result) {
      return progress && progress.loaded < progress.total ? "Loading TeX…"
        : fetching ? "Loading packages and fonts…" : "Typesetting…";
    }
    if (building) {
      return fetching ? "Loading packages and fonts…" : "Typesetting…";
    }
    if (!result.pdf) {
      return "No pages were produced.";
    }
    const { line } = result.runs[0];
    const passes = result.runs.length > 1 ? `, ${result.runs.length} passes` : "";
    const all = doneAfter ?? result.milliseconds;
    if (line === null && shownAfter === null) {
      return `Typeset in ${seconds(all)}${passes}.`;
    }
    const rest = shownAfter !== null && doneAfter !== null && doneAfter > shownAfter
      ? `, all pages in ${seconds(doneAfter)}`
      : "";
    const from = line === null ? "" : `, continuing at line ${line}`;
    return `Updated in ${seconds(shownAfter ?? all)}${rest}${from}${passes}.`;
  });

  function seconds(milliseconds: number) {
    return milliseconds < 1000 ? `${Math.round(milliseconds)} ms` : `${(milliseconds / 1000).toFixed(1)} s`;
  }

  function load(project: Record<string, Uint8Array>, example: boolean) {
    documents += 1;
    files = project;
    isExample = example;
    entries = entriesOf(project);
    entry = entries[0];
    choice = null;
    result = null;
    preview = null;
    failure = "";
    openFile(entry);
    void tick().then(() => editor?.reset());
    edited = null;
    changedAt = 0;
    unsaved = false;
    zoom = 1;
    void build();
  }

  function loadExample() {
    const encoder = new TextEncoder();
    load({
      "main.tex": encoder.encode(exampleDocument),
      "references.bib": encoder.encode(exampleBibliography)
    }, true);
  }

  function open(found: Record<string, Uint8Array>) {
    const project = Object.fromEntries(Object.entries(found).filter(([name]) => !isIgnored(name)));
    if (!entriesOf(project).length) {
      failure = "No LaTeX document was found (a .tex file with \\documentclass).";
      return;
    }
    load(project, false);
  }

  async function openChosen(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const chosen = Array.from(input.files ?? [], (file) => ({ name: file.webkitRelativePath || file.name, file }));
    await openFiles(chosen);
    input.value = "";
  }

  async function openFiles(chosen: { name: string; file: File }[]) {
    if (!chosen.length || !mayDiscard()) {
      return;
    }
    try {
      if (chosen.length === 1 && !isEditable(chosen[0].name)) {
        const [{ name, file }] = chosen;
        open(await unpack(name, new Uint8Array(await file.arrayBuffer())));
        return;
      }
      const read = await Promise.all(chosen.filter(({ name }) => !isIgnored(name)).map(async ({ name, file }) => (
        [name, new Uint8Array(await file.arrayBuffer())] as const
      )));
      open(withoutCommonFolder(Object.fromEntries(read)));
    } catch (error) {
      failure = error instanceof Error ? error.message : String(error);
    }
  }

  async function drop(event: DragEvent) {
    event.preventDefault();
    dragging = false;
    const entries = Array.from(event.dataTransfer?.items ?? []).flatMap((item) => item.webkitGetAsEntry() ?? []);
    await openFiles((await Promise.all(entries.map(filesOf))).flat());
  }

  async function filesOf(entry: FileSystemEntry): Promise<{ name: string; file: File }[]> {
    const name = entry.fullPath.slice(1);
    if (entry.isFile) {
      const file = await new Promise<File>((resolve, reject) => (entry as FileSystemFileEntry).file(resolve, reject));
      return [{ name, file }];
    }
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    const inside: FileSystemEntry[] = [];
    // A folder is read in parts, and an empty part is the end.
    for (;;) {
      const part = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject));
      if (!part.length) {
        break;
      }
      inside.push(...part);
    }
    return (await Promise.all(inside.map(filesOf))).flat();
  }

  function mayDiscard() {
    return !unsaved || confirm("Your changes are only in this tab. Leave them?");
  }

  function saveSource() {
    const url = URL.createObjectURL(new Blob([zip(files) as BlobPart], { type: "application/zip" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = `${title}.zip`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    unsaved = false;
  }

  function openFile(name: string) {
    active = name;
    opened = decode(files[name]);
  }

  function changed(text: string) {
    if (text === opened.text) {
      return;
    }
    opened = { text, latin1: opened.latin1 };
    files = { ...files, [active]: encode(text, opened.latin1) };
    unsaved = !isExample;
    edited = { file: active, line: editor?.caretLine() ?? 1 };
    changedAt = performance.now();
    current = false;
    clearTimeout(pause);
    pause = setTimeout(() => void build(), PAUSE_MS);
  }

  async function build() {
    const request = ++serial;
    const change = changedAt;
    const document = documents;
    const asked = { files, entry, program, automatic: !choice };
    clearTimeout(errorPause);
    building = true;
    fetching = false;
    current = false;
    shownAfter = null;
    doneAfter = null;
    try {
      const next = await client.build(files, entry, program, document, (draft) => {
        if (document === documents) {
          // Pages of a build that was overtaken by the next key are better than older ones.
          current = request === serial && change === changedAt;
          progress = null;
          failure = "";
          preview = draft;
        }
      });
      if (!next || document !== documents) {
        return;
      }
      const broken = next.messages.some(({ severity }) => severity === "error");
      const found = broken && asked.automatic ? discover(asked.files, asked.entry, next.log, asked.program) : null;
      if (found) {
        discovered = found;
        // A newer build has the wrong program too, and finds that out itself.
        if (request === serial && !choice) {
          void build();
        }
        return;
      }
      if (request !== serial) {
        if (next.pdf && !broken) {
          preview = { pdf: next.pdf, complete: true };
        }
        return;
      }
      if (broken && preview) {
        errorPause = setTimeout(() => publish(next), ERROR_PAUSE_MS);
      } else {
        publish(next);
      }
    } catch (error) {
      if (request === serial) {
        failure = error instanceof Error ? error.message : String(error);
        building = false;
      }
    }
  }

  function publish(next: TexResult) {
    result = next;
    failure = "";
    building = false;
    current = true;
    progress = null;
    preview = next.pdf ? { pdf: next.pdf, complete: true } : preview;
  }

  async function shown(drawn: TexPreview) {
    if (drawn !== preview || !current) {
      return;
    }
    if (changedAt) {
      const elapsed = performance.now() - changedAt;
      shownAfter ??= elapsed;
      if (!building) {
        doneAfter ??= elapsed;
      }
    }
    if (edited) {
      const wanted = edited;
      const place = await client.place(wanted);
      if (edited === wanted && (place || !building)) {
        edited = null;
      }
      if (place) {
        pages?.reveal(place);
      }
    }
  }

  async function showSource(page: number, x: number, y: number) {
    const source = await client.source(page, x, y);
    if (!source || !files[source.file]) {
      return;
    }
    await showLine(source.file, source.line);
  }

  async function showLine(file: string, line: number) {
    if (!isEditable(file)) {
      return;
    }
    openFile(file);
    pane = "source";
    await tick();
    editor?.select(line);
  }

  function chooseEntry(name: string) {
    documents += 1;
    entry = name;
    result = null;
    preview = null;
    changedAt = 0;
    openFile(name);
    void build();
  }

  function chooseProgram(name: string) {
    documents += 1;
    choice = isTexProgram(name) ? name : null;
    result = null;
    preview = null;
    progress = null;
    changedAt = 0;
    void build();
  }

  function describe({ file, line, text }: TexMessage) {
    const place = file ? `${file}${line ? `, line ${line}` : ""}: ` : "";
    const missing = /File `([^']+\.(?:sty|cls))' not found/.exec(text);
    return missing
      ? `${place}${missing[1]} is not among the packages of this page. You can add the file to your folder.`
      : `${place}${text}`;
  }

  $effect(() => {
    const url = pdfUrl;
    return () => URL.revokeObjectURL(url);
  });

  onMount(() => {
    client = new TexClient(
      () => new Worker(new URL("./tex.worker.ts", import.meta.url), { type: "module", name: "tex" }),
      new URL(assets, document.baseURI).href
    );
    client.onProgress = (loaded, total) => {
      progress = { loaded, total };
    };
    client.onFetching = () => {
      fetching = true;
    };
    loadExample();
    return () => {
      clearTimeout(pause);
      clearTimeout(errorPause);
      client.destroy();
    };
  });
</script>

<svelte:head>
  <title>latexd: LaTeX that follows your edits</title>
</svelte:head>

<svelte:window
  onbeforeunload={(event) => {
    if (unsaved) {
      event.preventDefault();
    }
  }}
  ondragover={(event) => {
    event.preventDefault();
    dragging = true;
  }}
  ondragleave={(event) => {
    if (!event.relatedTarget) {
      dragging = false;
    }
  }}
  ondrop={(event) => void drop(event)}
/>

<div class="studio" class:dragging data-pane={pane}>
  <header>
    <div class="brand">
      <h1>latexd</h1>
      <p>LaTeX that follows your edits. It runs in this browser tab, and your files stay on your computer.</p>
      <a href="https://github.com/seo-rii/latexd">GitHub</a>
    </div>
    <nav aria-label="Document">
      <label class="button">
        Open folder
        <input type="file" multiple webkitdirectory onchange={openChosen} />
      </label>
      <label class="button" title="A .zip or .tar.gz with the source of a paper">
        Open archive
        <input type="file" accept=".zip,.gz,.tgz,.tar,.tex" onchange={openChosen} />
      </label>
      {#if !isExample}
        <button type="button" onclick={() => { if (mayDiscard()) { loadExample(); } }}>Show the example</button>
      {/if}
      <button type="button" onclick={saveSource}>Save source</button>
      {#if pdfUrl}
        <a class="button" href={pdfUrl} download={`${title}.pdf`}>Save PDF</a>
      {/if}
    </nav>
  </header>

  <div class="panes" role="group" aria-label="Shown on small screens">
    <button type="button" aria-pressed={pane === "source"} onclick={() => { pane = "source"; }}>Source</button>
    <button type="button" aria-pressed={pane === "pages"} onclick={() => { pane = "pages"; }}>
      Pages{errors.length ? ` (${errors.length} error${errors.length > 1 ? "s" : ""})` : ""}
    </button>
  </div>

  <main>
    <section class="source" aria-label="Source">
      <div class="bar">
        <label>
          File
          <select aria-label="File" value={active} onchange={(event) => openFile(event.currentTarget.value)}>
            {#each names as name (name)}
              <option>{name}</option>
            {/each}
          </select>
        </label>
        {#if entries.length > 1}
          <label>
            Main file
            <select aria-label="Main file" value={entry} onchange={(event) => chooseEntry(event.currentTarget.value)}>
              {#each entries as name (name)}
                <option>{name}</option>
              {/each}
            </select>
          </label>
        {/if}
        <label>
          Program
          <select aria-label="Program" value={choice ?? ""} onchange={(event) => chooseProgram(event.currentTarget.value)}>
            <option value="">Automatic ({PROGRAMS[wanted].title})</option>
            {#each Object.entries(PROGRAMS) as [name, { title }] (name)}
              <option value={name}>{title}</option>
            {/each}
          </select>
        </label>
      </div>
      {#if names.length}
        <TexEditor bind:this={editor} file={active} text={opened.text} {errorLines} onChange={changed} />
      {/if}
      {#if errors.length || warnings.length}
        <details class="messages" open={errors.length > 0}>
          <summary>
            {errors.length ? `${errors.length} error${errors.length > 1 ? "s" : ""}` : "No errors"},
            {warnings.length} warning{warnings.length === 1 ? "" : "s"}
          </summary>
          <ul>
            {#each [...errors, ...warnings].slice(0, 100) as message}
              <li class:error={message.severity === "error"}>
                {#if message.file && message.line}
                  <button type="button" onclick={() => void showLine(message.file!, message.line!)}>
                    {describe(message)}
                  </button>
                {:else}
                  {describe(message)}
                {/if}
              </li>
            {/each}
          </ul>
        </details>
      {/if}
    </section>

    <section class="output" aria-label="Preview">
      <div class="bar">
        <p class="status" class:failed={Boolean(failure)} role="status" data-state={building ? "building" : failure ? "failed" : "done"}>
          {status}
        </p>
        <div class="zoom" role="group" aria-label="Zoom">
          <button type="button" aria-label="Smaller" disabled={zoom <= 0.5} onclick={() => { zoom = Math.max(0.5, zoom - 0.25); }}>−</button>
          <span>{Math.round(zoom * 100)}%</span>
          <button type="button" aria-label="Larger" disabled={zoom >= 3} onclick={() => { zoom = Math.min(3, zoom + 0.25); }}>+</button>
        </div>
      </div>
      {#if preview}
        <TexPages bind:this={pages} {preview} {zoom} onSource={(page, x, y) => void showSource(page, x, y)} onShown={(drawn) => void shown(drawn)} />
      {:else}
        <div class="waiting">
          {#if failure}
            <p>{failure}</p>
            <button type="button" onclick={() => void build()}>Try again</button>
          {:else if result && !result.pdf}
            <p>TeX stopped before it finished a page. The errors are listed below the source.</p>
          {:else if progress && progress.loaded < progress.total}
            <p>Loading {PROGRAMS[program].title} and its fonts. This is only needed once.</p>
            <progress value={progress.loaded} max={progress.total}></progress>
          {:else}
            <p>{fetching ? "Loading the packages and fonts of this document…" : "Typesetting the pages…"}</p>
          {/if}
        </div>
      {/if}
    </section>
  </main>
</div>

<style>
  .studio {
    --ink: #1f2433;
    --quiet: #5b6478;
    --line: #d9dde6;
    --accent: #0b6b67;
    display: grid;
    grid-template-rows: auto auto minmax(0, 1fr);
    height: 100dvh;
    background: #f7f8fb;
    color: var(--ink);
    color-scheme: light;
  }

  .dragging {
    outline: 3px dashed var(--accent);
    outline-offset: -6px;
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.5rem 1.5rem;
    padding: 0.6rem 1rem;
    border-bottom: 1px solid var(--line);
    background: #fff;
  }

  .brand {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.1rem 0.9rem;
    min-width: 0;
  }

  h1 {
    margin: 0;
    font-size: 1.15rem;
    letter-spacing: -0.01em;
  }

  p {
    margin: 0;
  }

  .brand p {
    color: var(--quiet);
    font-size: 0.875rem;
  }

  .brand a {
    color: var(--accent);
    font-size: 0.875rem;
    text-underline-offset: 0.2em;
  }

  nav {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }

  button,
  .button,
  select {
    box-sizing: border-box;
    padding: 0.35rem 0.7rem;
    border: 1px solid var(--line);
    border-radius: 0.4rem;
    background: #fff;
    color: inherit;
    font: inherit;
    font-size: 0.875rem;
    text-decoration: none;
    cursor: pointer;
  }

  button:hover:not(:disabled),
  .button:hover {
    border-color: var(--accent);
    color: var(--accent);
  }

  button:disabled {
    opacity: 0.45;
    cursor: default;
  }

  :is(button, a, select, summary):focus-visible,
  .button:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .button input {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }

  .panes {
    display: none;
  }

  main {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    min-height: 0;
  }

  section {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    min-width: 0;
    min-height: 0;
  }

  .source {
    border-right: 1px solid var(--line);
  }

  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.4rem 1rem;
    min-height: 2rem;
    padding: 0.4rem 1rem;
    border-bottom: 1px solid var(--line);
    font-size: 0.875rem;
  }

  .bar label {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
    color: var(--quiet);
  }

  .bar select {
    min-width: 0;
    max-width: 16rem;
    color: var(--ink);
  }

  .status {
    font-variant-numeric: tabular-nums;
  }

  .failed {
    color: #b42323;
  }

  .zoom {
    display: flex;
    align-items: center;
    gap: 0.3rem;
    font-variant-numeric: tabular-nums;
  }

  .zoom button {
    min-width: 2rem;
    padding-inline: 0.4rem;
  }

  .zoom span {
    min-width: 3rem;
    text-align: center;
  }

  .waiting {
    display: grid;
    align-content: center;
    justify-items: center;
    gap: 0.8rem;
    padding: 2rem;
    background: #dfe3ea;
    color: var(--quiet);
    text-align: center;
  }

  .waiting progress {
    width: min(20rem, 80%);
    accent-color: var(--accent);
  }

  .messages {
    max-height: 30vh;
    overflow: auto;
    border-top: 1px solid var(--line);
    background: #fff;
    font-size: 0.875rem;
  }

  .messages summary {
    padding: 0.45rem 1rem;
    color: var(--quiet);
    cursor: pointer;
  }

  .messages ul {
    margin: 0;
    padding: 0 1rem 0.6rem;
    list-style: none;
  }

  .messages li {
    padding: 0.2rem 0;
    color: var(--quiet);
    overflow-wrap: anywhere;
  }

  .messages li.error {
    color: #b42323;
  }

  .messages li button {
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    text-align: left;
    text-decoration: underline;
    text-underline-offset: 0.2em;
  }

  @media (max-width: 800px) {
    header {
      padding: 0.5rem 0.75rem;
    }

    .brand {
      flex: 1 0 100%;
      justify-content: space-between;
    }

    .brand p {
      display: none;
    }

    nav {
      display: grid;
      flex: 1;
      grid-template-columns: 1fr 1fr;
    }

    nav > * {
      text-align: center;
    }

    .panes {
      display: grid;
      grid-template-columns: 1fr 1fr;
      gap: 0.4rem;
      padding: 0.4rem 0.75rem;
      border-bottom: 1px solid var(--line);
    }

    .panes button {
      padding-block: 0.5rem;
    }

    .panes button[aria-pressed="true"] {
      border-color: var(--accent);
      background: var(--accent);
      color: #fff;
    }

    main {
      grid-template-columns: minmax(0, 1fr);
    }

    .bar {
      padding-inline: 0.75rem;
    }

    .source {
      border-right: 0;
    }

    [data-pane="source"] .output,
    [data-pane="pages"] .source {
      display: none;
    }
  }
</style>
