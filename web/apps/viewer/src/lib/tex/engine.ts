/** Builds LaTeX documents with TeX engines, continuing from checkpoints of earlier runs. */
import { Drafts, editsOf, PATIENCE_MS } from "./drafts.ts";
import { Figures, GS_ENVIRONMENT } from "./figures.ts";
import { Fonts } from "./fonts.ts";
import { ImageStore } from "./images.ts";
import { CODE, installed, Pictures, SLOW_LINE_MS, WORTHWHILE_MS, type SlowLine } from "./pictures.ts";
import { folderOf, PROGRAMS, type TexProgram } from "./programs.ts";
import {
  CARRIED, IMAGES, PROJECT, resolve, runTex, startTex, stillValid,
  type Checkpoint, type LineStart, type TexLibrary, type TexRun, type TexRunResult
} from "./system.ts";
import type { SourcePlace } from "./synctex.ts";

export type TexMessage = {
  severity: "error" | "warning";
  text: string;
  file: string | null;
  line: number | null;
};

export type TexBuild = {
  /** Null when the engine ended without a page. */
  pdf: Uint8Array | null;
  synctex: Uint8Array | null;
  log: string;
  messages: TexMessage[];
  /** One entry per run of the engine. `line` is where it continued, or null from the beginning. */
  runs: { milliseconds: number; line: number | null }[];
};

/** Pages of a build that is not finished. */
export type TexDraft = {
  pdf: Uint8Array;
  synctex: Uint8Array | null;
  pages: number;
  /** All pages, where only references can still change. Otherwise the first ones. */
  complete: boolean;
};

export type TexBuildOptions = {
  /** Another number means that the project is another one than before, and not a changed one. */
  document?: number;
  program?: TexProgram;
  now?: number;
  onDraft?: (draft: TexDraft) => void;
  /** Asked now and then. The build stops when it is true, unless nothing has been shown for a while. */
  outdated?: () => Promise<boolean>;
};

export type TexPrograms = {
  /** Loads a program that only some documents need. Without it, `module` does that. */
  prepare?: (name: "biber") => Promise<void>;
  /** A program by the name of its file, such as `pdftex` or `bibtex`. */
  module: (name: string) => WebAssembly.Module;
  library: TexLibrary;
  environment: Record<string, string>;
};

const MAX_RUNS = 6;
/** Checkpoints are closer together this far before an edit. */
const NEAR_BYTES = 4096;
const NEAR_BEGIN_BYTES = 200;
/** Checkpoints are at least this far apart, */
const INTERVAL_MS = 120;
/** and this many times as far as one of them takes. That is between 10 and 100 ms. */
const INTERVAL_SHARE = 6;
/** At places that matter, another checkpoint is taken after this time. */
const AGAIN_MS = 5;
const MAX_CHECKPOINTS = 10;
/** Whoever waits for the rest of the document sees the first pages before. */
const WHOLE_DELAY_MS = 300;
/** Runs that nobody waits for look this often whether there is something else to do. */
const SIDE_INTERVAL_MS = 250;
/** What BibTeX and Biber read. */
const DATABASE = /\.(bib|bst)$|\/biber\.conf$/;
/** An error in what the engine prints. */
const ERROR = /^(?:[^:\n]+:\d+: |! |!pdfTeX error: )/m;
/** What LuaTeX learns of fonts is written there, and saves the next runs that work. */
const CACHE = "/texmf-var/";
/** Sorts as in English unless the document has another language, and in the same order every time. */
const BIBER_ENVIRONMENT = { LANG: "en_US.UTF-8", LC_ALL: "C.UTF-8", PERL_HASH_SEED: "0" };
/** The exit code of an engine that cannot use what it remembers of an image. */
const IMAGE_CHANGED = 97;

type Kept = Checkpoint & { milliseconds: number; slow: SlowLine[] };
type Stop = (broken: boolean) => Promise<boolean>;
type Early = {
  show: (draft: TexDraft) => void;
  edits: ReturnType<typeof editsOf>;
  delay: number;
  /** Pages with earlier pictures are worth a run of their own. */
  whole: boolean;
};

export class TexEngine {
  private readonly programs: TexPrograms;
  private readonly library: TexLibrary;
  /** What LuaTeX has written about fonts. */
  readonly cache = new Map<string, Uint8Array>();
  private program: TexProgram = "pdflatex";
  private checkpoints: Kept[] = [];
  private carried = new Map<string, Uint8Array>();
  private bibliography: { inputs: Map<string, Uint8Array>; bbl: Uint8Array | null; log: string } | null = null;
  /** Biber after it has loaded its modules, which takes longer than most bibliographies. */
  private biber: Checkpoint | null = null;
  private entry = "";
  private document = 0;
  private images = new ImageStore();
  private readonly figures: Figures;
  private readonly fonts: Fonts;
  private pictures = new Pictures();
  private project: Map<string, Uint8Array> = new Map();
  /** Of the last complete run. */
  private last: {
    reads: Set<string>; milliseconds: number; slow: SlowLine[]; broken: boolean; run: TexRun; job: string;
  } | null = null;
  /** The project whose pages can be seen up to the last one. */
  private visible: Map<string, Uint8Array> | null = null;
  /** Whether the previous build was stopped before it showed anything. */
  private stoppedEarly = false;
  /** Names of project files by the path that the engine sees. */
  private names = new Map<string, string>();

  constructor(programs: TexPrograms) {
    this.programs = programs;
    const { library } = programs;
    this.library = {
      size: (path) => this.cache.get(path)?.length ?? library.size(path),
      read: (path) => this.cache.get(path) ?? library.read(path),
      isDirectory: (path) => library.isDirectory(path),
      list: (path) => library.list?.(path) ?? []
    };
    this.figures = new Figures(programs);
    this.fonts = new Fonts(programs);
  }

  /** Resolves to null when the build was stopped because it is outdated. */
  async build(
    files: Record<string, Uint8Array>, entry: string,
    { document = 0, program = "pdflatex", now = Date.now(), onDraft, outdated }: TexBuildOptions = {}
  ): Promise<TexBuild | null> {
    if (entry !== this.entry || document !== this.document || program !== this.program) {
      this.entry = entry;
      this.document = document;
      this.program = program;
      this.checkpoints = [];
      this.carried = new Map();
      this.bibliography = null;
      this.last = null;
      this.visible = null;
      this.pictures = new Pictures();
    }
    const project = this.mount(files);
    this.pictures.update(this.project, project, this.carried);
    this.project = project;
    const file = entry.split("/").slice(folderOf(files, entry).length).join("/");
    const job = `${PROJECT}/${file.replace(/^.*\//, "").replace(/\.[^.]*$/, "")}`;
    const runs: TexBuild["runs"] = [];
    let shown = false;
    const show = onDraft && ((draft: TexDraft) => {
      shown = true;
      onDraft(draft);
    });
    // Whoever types faster than the first page comes sees at least every second build.
    const stop = async (broken: boolean) => (
      Boolean(await outdated?.()) && (shown || broken || !this.stoppedEarly)
    );
    let result: TexRunResult;
    let printed: ReturnType<TexEngine["print"]>;
    let settled = false;
    do {
      const inputs = new Map([...project, ...this.carried]);
      const started = performance.now();
      // Changes of the user are shown first, and what later runs correct is less urgent.
      const known = runs.length ? null : this.last && this.visible;
      const early = show && {
        show,
        edits: known ? editsOf(known, project, this.last!.reads) : [],
        delay: known ? 0 : PATIENCE_MS,
        whole: Boolean(known)
      };
      const run = await this.runOnce(inputs, file, job, now, early, stop);
      if (!run) {
        this.stoppedEarly = !shown;
        return null;
      }
      const { outcome, line } = run;
      runs.push({ milliseconds: performance.now() - started, line });
      result = outcome;
      const carried = new Map(Array.from(outcome.outputs).filter(([path]) => CARRIED.test(path)));
      // A document can hold its bibliography in a `filecontents` environment.
      const written = Array.from(outcome.outputs).filter(([path]) => DATABASE.test(path));
      const bbl = await this.makeBibliography(
        new Map([...inputs, ...written, ...carried]), carried, project.get(`${job}.bbl`) ?? null, job, now
      );
      if (bbl) {
        carried.set(`${job}.bbl`, bbl);
      }
      settled = sameFiles(carried, this.carried);
      this.carried = carried;
      if (!settled && show && runs.length < MAX_RUNS) {
        const next = this.checkpointFor(new Map([...project, ...carried])).from;
        const { pdf } = !ERROR.test(outcome.terminal)
          && this.last!.milliseconds - (next?.milliseconds ?? 0) >= PATIENCE_MS
          ? this.print(outcome.outputs, inputs, job, now)
          : { pdf: null };
        if (pdf) {
          this.visible = project;
          show({ pdf, synctex: outcome.outputs.get(`${job}.synctex`) ?? null, pages: Infinity, complete: true });
        }
      } else {
        printed = this.print(outcome.outputs, inputs, job, now);
      }
    } while (!settled && runs.length < MAX_RUNS);
    this.stoppedEarly = false;
    this.visible = project;
    const nameOf = (path: string) => this.names.get(resolve(path)) ?? null;
    const log = new TextDecoder("latin1").decode(result.outputs.get(`${job}.log`) ?? new Uint8Array());
    return {
      pdf: printed!.pdf,
      synctex: result.outputs.get(`${job}.synctex`) ?? null,
      log,
      messages: [
        ...messagesOf(log, nameOf),
        ...printed!.messages,
        ...bibliographyMessages(this.bibliography?.log ?? "", nameOf)
      ],
      runs
    };
  }

  /** Paths of the project as the engine sees them from the folder in which it works. */
  private mount(files: Record<string, Uint8Array>) {
    const folder = folderOf(files, this.entry);
    const project = new Map<string, Uint8Array>();
    this.names.clear();
    for (const [name, bytes] of Object.entries(files)) {
      const parts = name.split("/");
      let shared = 0;
      while (shared < folder.length && folder[shared] === parts[shared]) {
        shared += 1;
      }
      const path = resolve([...folder.slice(shared).map(() => ".."), ...parts.slice(shared)].join("/"));
      project.set(path, bytes);
      this.names.set(path, name);
    }
    return project;
  }

  projectSource({ file, line }: SourcePlace): SourcePlace | null {
    const name = this.names.get(resolve(file));
    return name === undefined ? null : { file: name, line };
  }

  engineSource({ file, line }: SourcePlace): SourcePlace | null {
    for (const [path, name] of this.names) {
      if (name === file) {
        return { file: path, line };
      }
    }
    return null;
  }

  /** Runs BibTeX or Biber when the document asks for it and its input is new. */
  private async makeBibliography(
    inputs: Map<string, Uint8Array>, written: Map<string, Uint8Array>, finished: Uint8Array | null, job: string, now: number
  ) {
    const databases = Array.from(inputs.keys()).filter((path) => DATABASE.test(path));
    const control = written.get(`${job}.bcf`);
    const texts = Array.from(inputs).filter(([path]) => path.endsWith(".aux"))
      .map(([, bytes]) => new TextDecoder("latin1").decode(bytes));
    const asked = texts.join("\n").match(/^\\(citation|bibdata|bibstyle)\{.*\}/gm) ?? [];
    // Papers often come with the finished bibliography, but without its databases.
    if (
      !(control || asked.some((line) => line.startsWith("\\bibdata"))) || !databases.length
      || (finished && !databases.some((path) => path.endsWith(".bib")))
    ) {
      this.bibliography = null;
      return null;
    }
    const read = new Map(databases.map((path) => [path, inputs.get(path)!]));
    read.set("asked", control ?? new TextEncoder().encode(asked.join("\n")));
    if (finished) {
      read.set("finished", finished);
    }
    if (!this.bibliography || !sameFiles(read, this.bibliography.inputs)) {
      const name = job.slice(PROJECT.length + 1);
      const result = control
        ? await this.runBiber(name, inputs, now)
        : runTex(this.programs.module("bibtex"), this.library, {
          arguments: ["/bin/bibtex", name], environment: this.programs.environment, inputs, now
        });
      const made = result.outputs.get(`${job}.bbl`) ?? null;
      const entries = (bytes: Uint8Array) => new TextDecoder("latin1").decode(bytes).split("\\bibitem").length - 1;
      // RevTeX writes a database of its own, and then BibTeX lists nothing but the entries of that one.
      const incomplete = made && finished && /I couldn't open (database|style) file/.test(result.terminal)
        && entries(finished) > entries(made);
      this.bibliography = {
        inputs: read,
        bbl: incomplete ? null : made,
        // The terminal has a character for each byte.
        log: new TextDecoder().decode(Uint8Array.from(result.terminal, (character) => character.charCodeAt(0)))
      };
    }
    return this.bibliography.bbl;
  }

  private async runBiber(name: string, inputs: Map<string, Uint8Array>, now: number) {
    await this.programs.prepare?.("biber");
    const module = this.programs.module("biber");
    const run: TexRun = {
      arguments: ["/bin/biber", name], environment: { ...this.programs.environment, ...BIBER_ENVIRONMENT }, inputs, now
    };
    if (!this.biber) {
      const { value, done } = startTex(module, this.library, { ...run, inputs: new Map(), onStart: () => true }).next();
      if (done) {
        throw new Error(`cannot start Biber: ${value.terminal}`);
      }
      this.biber = value;
    }
    const result = runTex(module, this.library, { ...run, from: this.biber });
    if (result.exitCode === 0 || result.exitCode === 2) {
      // It ends with 2 after errors that it has reported.
      return result;
    }
    const reason = result.terminal.trimEnd().split("\n").at(-1);
    return { ...result, terminal: `${result.terminal}\nERROR - ${reason} (exit code ${result.exitCode})\n` };
  }

  private readonly execute: TexRun["execute"] = (command, read, now) => (
    this.figures.run(command, read, now) ?? this.fonts.run(command, now)
  );

  /** The PDF of a run. Some engines leave it to another program. */
  private print(
    outputs: Map<string, Uint8Array>, inputs: Map<string, Uint8Array>, job: string, now: number
  ): { pdf: Uint8Array | null; messages: TexMessage[] } {
    const files = new Map([...inputs, ...outputs]);
    const messages: TexMessage[] = [];
    // A PDF of the project itself is not the result.
    let pages = outputs.get(`${job}.pdf`);
    for (const { program, from, to, arguments: words } of PROGRAMS[this.program].converters) {
      if (!files.get(`${job}.${from}`)?.length) {
        return { pdf: null, messages };
      }
      const result = runTex(this.programs.module(program), this.library, {
        arguments: [`/bin/${program}`, ...words(`${job}.${from}`, `${job}.${to}`)],
        environment: { ...this.programs.environment, LATEXD_SESSION_PACKED: IMAGES, ...GS_ENVIRONMENT },
        inputs: files,
        now,
        images: this.images,
        execute: this.execute
      });
      messages.push(...converterMessages(program, result));
      pages = result.exitCode === 0 ? result.outputs.get(`${job}.${to}`) : undefined;
      if (!pages) {
        return { pdf: null, messages };
      }
      files.set(`${job}.${to}`, pages);
    }
    return { pdf: pages?.length ? pages : null, messages };
  }

  private checkpointFor(inputs: Map<string, Uint8Array>) {
    const invalid = this.checkpoints.findIndex((checkpoint) => !stillValid(checkpoint, inputs));
    const kept = invalid < 0 ? this.checkpoints : this.checkpoints.slice(0, invalid);
    return { kept, from: kept.at(-1), next: this.checkpoints[kept.length] };
  }

  private async runOnce(
    inputs: Map<string, Uint8Array>, entry: string, job: string, now: number,
    early: Early | undefined,
    stop: Stop,
    images = true
  ): Promise<{ outcome: TexRunResult; line: number | null } | null> {
    const { kept, from, next } = this.checkpointFor(inputs);
    // Text is usually edited where it was edited last, so the best checkpoint is just before it.
    const edited = next ? firstDifference(next, inputs) : null;
    this.checkpoints = kept;
    /** What is not part of the build: checkpoints, drafts, and other work of the page. */
    let paused = 0;
    const started = performance.now() - (from?.milliseconds ?? 0);
    const elapsed = () => performance.now() - started - paused;
    let last = elapsed();
    let interval = INTERVAL_MS;
    let asked = 0;
    const source = inputs.get(`${PROJECT}/${entry}`);
    const begin = new TextDecoder("latin1").decode(source).search(/^[ \t]*\\begin\{document\}/m);
    let preamble = false;
    let drafts = early && new Drafts(
      early.edits, early.delay, last, from?.pages ?? 0, this.last?.milliseconds ?? null
    );
    let wantsDraft = false;
    // A run with earlier pictures delays this one, so it has to be much shorter.
    const slowBefore = new Set<string>();
    let expected = 0;
    for (const { text, start, milliseconds } of this.last?.slow ?? []) {
      if (start >= last) {
        slowBefore.add(text);
        expected += milliseconds;
      }
    }
    let whole = early?.whole && Math.min(expected, this.pictures.saved) >= WORTHWHILE_MS
      && expected >= (this.last!.milliseconds - last) / 2;
    let wantsWhole = false;
    let reachedAt = Infinity;
    const slow = [...(from?.slow ?? [])];
    let current: { path: string; position: number; bytes: Uint8Array; start: number } | null = null;
    const wantsCheckpoint = (line: LineStart) => {
      const { path, position, bytes, finished } = line;
      const time = elapsed();
      if (current && time - current.start >= SLOW_LINE_MS) {
        const end = lineEnd(current.bytes, current.position);
        slow.push({
          path: current.path, end, start: current.start, milliseconds: time - current.start,
          text: textOf(current.bytes, current.position, end)
        });
      }
      current = { path, position, bytes, start: time };
      // The auxiliary files are read and written from the beginning of the document on.
      preamble = !line.outputs.has(`${job}.aux`);
      if (preamble) {
        // TeX looks for an argument behind the last package, so it may be too late at the beginning.
        const near = path === `${PROJECT}/${entry}` && begin >= 0 && begin - position < NEAR_BEGIN_BYTES;
        return time - last > (near ? AGAIN_MS : interval);
      }
      wantsDraft = finished && (drafts?.wants(line, time) ?? false);
      if (wantsDraft) {
        // The page with the edit comes first, and then all others.
        wantsWhole = Boolean(whole);
        return true;
      }
      if (whole && drafts?.reached && finished) {
        reachedAt = Math.min(reachedAt, time);
        wantsWhole = time - reachedAt > WHOLE_DELAY_MS
          || slowBefore.has(textOf(bytes, position, lineEnd(bytes, position)));
        if (wantsWhole) {
          return true;
        }
      }
      const distance = edited?.path === path ? edited.position - position : -1;
      if (distance >= 0 && lineEnd(bytes, position) > edited!.position) {
        return time - last > AGAIN_MS;
      }
      // The edited line may be inside of a macro, where no checkpoint can be taken. The end of a
      // line is a better place than its beginning, because less has to be done again.
      const near = distance >= 0 && distance < NEAR_BYTES;
      return time - last > interval * (near ? 1 / 3 : finished ? 1 : 2);
    };
    const onLine = (line: LineStart) => {
      asked = performance.now();
      return wantsCheckpoint(line);
    };
    const recipe = PROGRAMS[this.program];
    const engine = this.programs.module(recipe.engine);
    const run: TexRun = {
      arguments: [
        `/bin/${recipe.engine}`, `-fmt=${this.program}`, `-progname=${this.program}`, ...recipe.arguments,
        "-interaction=nonstopmode",
        "-file-line-error", "-synctex=-1", `-jobname=${job.slice(PROJECT.length + 1)}`, entry
      ],
      environment: { ...this.programs.environment, ...(images && { LATEXD_SESSION_PACKED: IMAGES }) },
      inputs,
      now,
      images: this.images,
      execute: this.execute,
      from,
      onLine
    };
    const steps = startTex(engine, this.library, run);
    for (;;) {
      const { done, value } = steps.next();
      if (done) {
        const milliseconds = elapsed();
        if (images && value.exitCode === IMAGE_CHANGED) {
          this.checkpoints = [];
          this.images = new ImageStore();
          return this.runOnce(inputs, entry, job, now, early, stop, false);
        }
        this.last = {
          reads: value.reads, milliseconds, slow, broken: ERROR.test(value.terminal), run: { ...run, from: undefined }, job
        };
        for (const [path, bytes] of value.outputs) {
          if (path.startsWith(CACHE)) {
            this.cache.set(path, bytes);
          }
        }
        const line = from ? lineNumber(inputs.get(from.next.path)!, from.next.position) : null;
        return { outcome: value, line };
      }
      const pause = performance.now();
      interval = Math.max(interval, (pause - asked) * INTERVAL_SHARE);
      paused += pause - asked;
      const checkpoint = Object.assign(value, { milliseconds: elapsed(), preamble, slow: [...slow] });
      if (preamble && this.checkpoints.at(-1)?.preamble) {
        // Later runs only need the last one before the auxiliary files are read.
        this.checkpoints.pop();
      }
      this.checkpoints.push(checkpoint);
      this.thinOut();
      const broken = ERROR.test(checkpoint.terminal);
      if (wantsDraft) {
        // The ending causes errors of its own, so only those before it count.
        const draft = broken ? null : this.draft(checkpoint, run, job);
        if (draft) {
          early!.show(draft);
        }
        drafts!.shown(draft?.pages ?? checkpoint.pages, checkpoint.milliseconds, performance.now() - pause);
      }
      if (wantsWhole) {
        wantsWhole = whole = false;
        const shown = await this.withPictures(checkpoint, run, job, false, () => stop(false));
        if (shown?.stopped) {
          return null;
        }
        const pdf = shown?.usable ? this.print(shown.outputs, shown.inputs, job, now).pdf : null;
        if (pdf) {
          early!.show({
            pdf, synctex: shown!.outputs.get(`${job}.synctex`) ?? null, pages: Infinity, complete: true
          });
          // There is nothing left to show early.
          drafts = undefined;
        }
      }
      if (await stop(broken)) {
        return null;
      }
      paused += performance.now() - pause;
      last = checkpoint.milliseconds;
    }
  }

  /**
   * Runs the rest of the document from a checkpoint, either with earlier pictures or to record the
   * ones that are not known yet. What is recorded until it is stopped can be used.
   */
  private async withPictures(
    from: Checkpoint, run: TexRun, job: string, record: boolean, stop: () => Promise<boolean>
  ) {
    const inputs = this.pictures.inputs(from, new Map(run.inputs), this.library.read(CODE), record);
    if (!inputs) {
      return null;
    }
    const engine = this.programs.module(PROGRAMS[this.program].engine);
    let last = performance.now();
    const side: TexRun = {
      ...run, inputs, from, timed: true, onLine: ({ finished }) => finished && performance.now() - last > SIDE_INTERVAL_MS
    };
    const steps = startTex(engine, this.library, side);
    let result: TexRunResult;
    let stopped = false;
    for (;;) {
      const { done, value } = steps.next();
      if (done) {
        result = value;
        break;
      }
      if (await stop()) {
        stopped = true;
        result = runTex(engine, this.library, { ...side, from: value, onLine: undefined, ending: Drafts.ending });
        break;
      }
      last = performance.now();
    }
    const { outputs, terminal } = result;
    const log = outputs.get(`${job}.log`);
    // The commands may have been read in a place where they do not work.
    const usable = installed(log) && (stopped || this.last!.broken || !ERROR.test(terminal));
    return { outputs, inputs, log, usable, stopped };
  }

  /** Records pictures that made the last build slow, so that later drafts have them. */
  async record(outdated: () => Promise<boolean>) {
    const begin = this.checkpoints.find(({ preamble }) => preamble);
    // A picture is shown as a page of a PDF, which dvips cannot do.
    if (!this.last || !begin || this.program === "latex") {
      return;
    }
    const { run, slow, job } = this.last;
    const places = this.pictures.unseen(slow, begin.milliseconds, run.inputs);
    const recorded = places && await this.withPictures(begin, run, job, true, outdated);
    if (recorded) {
      const { outputs, inputs, log, usable, stopped } = recorded;
      const pdf = usable ? this.print(outputs, inputs, job, run.now).pdf : null;
      this.pictures.add(pdf, log, stopped ? [] : places, begin);
    }
  }

  /** The pages that are finished at a checkpoint. */
  private draft(from: Checkpoint, run: TexRun, job: string): TexDraft | null {
    const { outputs, pages } = runTex(this.programs.module(PROGRAMS[this.program].engine), this.library, {
      ...run, from, onLine: undefined, ending: Drafts.ending
    });
    const { pdf } = this.print(outputs, new Map(run.inputs), job, run.now);
    return pdf
      ? { pdf, synctex: outputs.get(`${job}.synctex`) ?? null, pages, complete: false }
      : null;
  }

  /** Removes the checkpoint that is closest to its neighbours, but not the first or last one. */
  private thinOut() {
    if (this.checkpoints.length <= MAX_CHECKPOINTS) {
      return;
    }
    const written = this.checkpoints.map((checkpoint) => (
      Array.from(checkpoint.outputs.values()).reduce((sum, output) => sum + (output?.size ?? 0), 0)
    ));
    let closest = 1;
    for (let index = 2; index < this.checkpoints.length - 1; index += 1) {
      if (written[index + 1] - written[index - 1] < written[closest + 1] - written[closest - 1]) {
        closest = index;
      }
    }
    this.checkpoints.splice(closest, 1);
  }
}

function lineEnd(bytes: Uint8Array, position: number) {
  const end = bytes.indexOf(10, position);
  return end < 0 ? bytes.length : end + 1;
}

function textOf(bytes: Uint8Array, start: number, end: number) {
  return new TextDecoder("latin1").decode(bytes.subarray(start, end));
}

function lineNumber(bytes: Uint8Array, position: number) {
  let line = 1;
  for (let index = bytes.indexOf(10); index >= 0 && index < position; index = bytes.indexOf(10, index + 1)) {
    line += 1;
  }
  return line;
}

function sameFiles(left: Map<string, Uint8Array>, right: Map<string, Uint8Array>) {
  return left.size === right.size && Array.from(left).every(([path, bytes]) => {
    const other = right.get(path);
    return other?.length === bytes.length && other.every((byte, index) => byte === bytes[index]);
  });
}

/** The first place where the inputs differ from what a run read before it took a checkpoint. */
function firstDifference(checkpoint: Checkpoint, inputs: Map<string, Uint8Array>) {
  for (const [path, read] of checkpoint.reads) {
    const now = inputs.get(path);
    if (!now || now === read.bytes) {
      continue;
    }
    let position = 0;
    while (position < read.until && position < now.length && now[position] === read.bytes[position]) {
      position += 1;
    }
    if (position < read.until) {
      return { path, position };
    }
  }
  return null;
}

/** Errors and warnings of a log that was written with `-file-line-error`. */
export function messagesOf(log: string, nameOf: (path: string) => string | null): TexMessage[] {
  const messages: TexMessage[] = [];
  // Packages mark the other lines of a message with their name.
  const lines = log.replace(/^(.*\b(?:Package|Class|Module) (\S+) (?:Error|Warning): .*)((?:\n\(\2\) .*)+)/gm, (_, first, name, rest) => (
    first + rest.split(`\n(${name})`).map((line: string) => line.trim()).join(" ")
  // An error of a package in Lua has the place of `error`, and then the message.
  )).replace(/^\S[^:]*:\d+: \n(?=.)/gm, "! ").split("\n");
  for (const [index, text] of lines.entries()) {
    // The number counts the lines of the code in Lua. Where that is comes after the error.
    const code = /^[^\t]*\[\\directlua\]:\d+: (.*)$/.exec(text);
    if (code) {
      const place = lines.slice(index + 1, index + 40).map((line) => /^l\.(\d+) /.exec(line)).find(Boolean);
      messages.push({ severity: "error", text: code[1], file: null, line: place ? Number(place[1]) : null });
      continue;
    }
    // Lua lists the functions that led to an error behind tabs.
    const error = /^([^:\t][^:]*):(\d+): (.*)$/.exec(text);
    if (error) {
      const file = nameOf(error[1]);
      // An error in a package is reported there, but it has its cause in the document.
      messages.push({ severity: "error", text: error[3], file, line: file ? Number(error[2]) : null });
      continue;
    }
    const other = /^!(?: |(?=pdfTeX error: ))(.*)$/.exec(text);
    if (other) {
      const line = /on input line (\d+)/.exec(text);
      messages.push({ severity: "error", text: other[1], file: null, line: line ? Number(line[1]) : null });
      continue;
    }
    const warning = /^(?:LaTeX|(?:Package|Class|Module) \S+)(?: Font)? Warning: (.*)$/.exec(text);
    if (warning) {
      const line = /on input line (\d+)/.exec(text);
      messages.push({ severity: "warning", text: warning[1], file: null, line: line ? Number(line[1]) : null });
    }
  }
  return messages;
}

/** Pictures that are left out are a common reason for a page that looks wrong. */
function converterMessages(program: string, { terminal, exitCode }: TexRunResult): TexMessage[] {
  const message = (severity: TexMessage["severity"], text: string) => ({ severity, text, file: null, line: null });
  const messages = Array.from(terminal.matchAll(/^(?:xdvipdfmx:(?:warning|fatal)|dvips): (.*)$/gm), ([, text]) => (
    message("warning", text)
  ));
  if (exitCode !== 0) {
    const reason = /^(?:Error: .*|.*fatal: .*|dvips: ! .*)$/m.exec(terminal)?.[0] ?? `exit code ${exitCode}`;
    messages.push(message("error", `${program} could not make a PDF: ${reason}`));
  }
  return messages;
}

/** Warnings of BibTeX, and what Biber reports. */
export function bibliographyMessages(terminal: string, nameOf: (path: string) => string | null): TexMessage[] {
  const messages: TexMessage[] = [];
  let database = "";
  for (const line of terminal.split("\n")) {
    database = /^INFO - Found BibTeX data source '(.*)'$/.exec(line)?.[1] ?? database;
    const [, level, text] = /^(?:Warning--|(WARN|ERROR) - )(.*)$/.exec(line) ?? [];
    if (text === undefined) {
      continue;
    }
    // Biber reads a copy of the database with the same lines.
    const [, number, problem] = /^BibTeX subsystem: \S+, line (\d+), (.*)$/.exec(text) ?? [];
    const file = number ? nameOf(database) : null;
    messages.push({
      severity: level === "ERROR" ? "error" : "warning",
      text: `${level ? "Biber" : "BibTeX"}: ${problem ?? text}`,
      file,
      line: file ? Number(number) : null
    });
  }
  return messages;
}
