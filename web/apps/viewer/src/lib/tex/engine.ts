/** Builds LaTeX documents with pdfTeX, continuing from checkpoints of earlier runs. */
import {
  CARRIED, PROJECT, resolve, runTex, stillValid, type Checkpoint, type LineStart, type TexLibrary, type TexRunResult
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

export type TexPrograms = {
  tex: WebAssembly.Module;
  bibtex: () => WebAssembly.Module;
  library: TexLibrary;
  environment: Record<string, string>;
};

const MAX_RUNS = 6;
/** A checkpoint takes about 20 ms, so they are at least this far apart. */
const INTERVAL_MS = 120;
const MAX_CHECKPOINTS = 10;

export class TexEngine {
  private readonly programs: TexPrograms;
  private bibtex: WebAssembly.Module | null = null;
  private checkpoints: Checkpoint[] = [];
  private carried = new Map<string, Uint8Array>();
  private bibliography: { inputs: Map<string, Uint8Array>; bbl: Uint8Array | null; log: string } | null = null;
  private entry = "";
  /** Names of project files by the path that the engine sees. */
  private names = new Map<string, string>();

  constructor(programs: TexPrograms) {
    this.programs = programs;
  }

  build(files: Record<string, Uint8Array>, entry: string, now = Date.now()): TexBuild {
    if (entry !== this.entry) {
      this.entry = entry;
      this.checkpoints = [];
      this.carried = new Map();
      this.bibliography = null;
    }
    const project = this.mount(files);
    const file = entry.slice(entry.lastIndexOf("/") + 1);
    const job = `${PROJECT}/${file.replace(/\.[^.]*$/, "")}`;
    const runs: TexBuild["runs"] = [];
    let result: TexRunResult;
    let settled = false;
    do {
      const inputs = new Map([...project, ...this.carried]);
      const started = performance.now();
      const { outcome, line } = this.runOnce(inputs, file, job, now);
      runs.push({ milliseconds: performance.now() - started, line });
      result = outcome;
      const carried = new Map(Array.from(outcome.outputs).filter(([path]) => CARRIED.test(path)));
      const bbl = this.makeBibliography(new Map([...inputs, ...carried]), job, now);
      if (bbl) {
        carried.set(`${job}.bbl`, bbl);
      }
      settled = sameFiles(carried, this.carried);
      this.carried = carried;
    } while (!settled && runs.length < MAX_RUNS);
    const log = new TextDecoder("latin1").decode(result.outputs.get(`${job}.log`) ?? new Uint8Array());
    const pdf = result.outputs.get(`${job}.pdf`);
    return {
      pdf: pdf?.length ? pdf : null,
      synctex: result.outputs.get(`${job}.synctex`) ?? null,
      log,
      messages: [
        ...messagesOf(log, (path) => this.names.get(resolve(path)) ?? null),
        ...bibliographyMessages(this.bibliography?.log ?? "")
      ],
      runs
    };
  }

  /** The engine works in the folder of the entry, as someone who calls it by hand would. */
  private mount(files: Record<string, Uint8Array>) {
    const folder = this.entry.split("/").slice(0, -1);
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

  /** Runs BibTeX when the document asks for it and its input is new. */
  private makeBibliography(inputs: Map<string, Uint8Array>, job: string, now: number) {
    const texts = Array.from(inputs).filter(([path]) => path.endsWith(".aux"))
      .map(([, bytes]) => new TextDecoder("latin1").decode(bytes));
    const asked = texts.join("\n").match(/^\\(citation|bibdata|bibstyle)\{.*\}/gm) ?? [];
    const databases = Array.from(inputs.keys()).filter((path) => /\.(bib|bst)$/.test(path));
    if (!asked.some((line) => line.startsWith("\\bibdata")) || !databases.length) {
      return null;
    }
    const read = new Map(databases.map((path) => [path, inputs.get(path)!]));
    read.set("asked", new TextEncoder().encode(asked.join("\n")));
    if (!this.bibliography || !sameFiles(read, this.bibliography.inputs)) {
      this.bibtex ??= this.programs.bibtex();
      const result = runTex(this.bibtex, this.programs.library, {
        arguments: ["/bin/bibtex", job.slice(PROJECT.length + 1)],
        environment: this.programs.environment,
        inputs,
        now
      });
      this.bibliography = {
        inputs: read, bbl: result.outputs.get(`${job}.bbl`) ?? null, log: result.terminal
      };
    }
    return this.bibliography.bbl;
  }

  private runOnce(inputs: Map<string, Uint8Array>, entry: string, job: string, now: number) {
    const previous = this.checkpoints;
    const usable = previous.findIndex((checkpoint) => !stillValid(checkpoint, inputs));
    const kept = usable < 0 ? previous : previous.slice(0, usable);
    const from = kept.at(-1);
    // Text is usually edited where it was edited last, so the best checkpoint is just before it.
    const edited = previous[kept.length] ? firstDifference(previous[kept.length], inputs) : null;
    this.checkpoints = kept;
    let last = performance.now();
    let inBody = kept.length > 0;
    const wanted = ({ path, position, bytes }: LineStart) => {
      const isEntry = path === `${PROJECT}/${entry}`;
      if (!inBody) {
        inBody = isEntry && startsWith(bytes, position, "\\begin{document}");
        return inBody;
      }
      const now = performance.now();
      if (edited?.path === path && lineEnd(bytes, position) > edited.position && position <= edited.position) {
        return position !== from?.next.position || path !== from.next.path;
      }
      return isEntry && now - last > INTERVAL_MS;
    };
    const outcome = runTex(this.programs.tex, this.programs.library, {
      arguments: [
        "/bin/pdftex", "-fmt=pdflatex", "-progname=pdflatex", "-interaction=nonstopmode",
        "-file-line-error", "-synctex=-1", `-jobname=${job.slice(PROJECT.length + 1)}`, entry
      ],
      environment: this.programs.environment,
      inputs,
      now,
      from,
      onLine: wanted,
      onCheckpoint: (checkpoint) => {
        this.checkpoints.push(checkpoint);
        this.thinOut();
        last = performance.now();
      }
    });
    const line = from ? lineNumber(inputs.get(from.next.path)!, from.next.position) : null;
    return { outcome, line };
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

function lineNumber(bytes: Uint8Array, position: number) {
  let line = 1;
  for (let index = bytes.indexOf(10); index >= 0 && index < position; index = bytes.indexOf(10, index + 1)) {
    line += 1;
  }
  return line;
}

function startsWith(bytes: Uint8Array, position: number, text: string) {
  while (bytes[position] === 32 || bytes[position] === 9) {
    position += 1;
  }
  for (let index = 0; index < text.length; index += 1) {
    if (bytes[position + index] !== text.charCodeAt(index)) {
      return false;
    }
  }
  return true;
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
  const lines = log.split("\n");
  for (const text of lines) {
    const error = /^([^:]+):(\d+): (.*)$/.exec(text);
    if (error) {
      const file = nameOf(error[1]);
      // An error in a package is reported there, but it has its cause in the document.
      messages.push({ severity: "error", text: error[3], file, line: file ? Number(error[2]) : null });
      continue;
    }
    if (text.startsWith("! ")) {
      messages.push({ severity: "error", text: text.slice(2), file: null, line: null });
      continue;
    }
    const warning = /^(?:LaTeX|Package \S+|Class \S+)(?: Font)? Warning: (.*)$/.exec(text);
    if (warning) {
      const line = /on input line (\d+)/.exec(text);
      messages.push({ severity: "warning", text: warning[1], file: null, line: line ? Number(line[1]) : null });
    }
  }
  return messages;
}

function bibliographyMessages(terminal: string): TexMessage[] {
  return Array.from(terminal.matchAll(/^Warning--(.*)$/gm), ([, text]) => (
    { severity: "warning", text: `BibTeX: ${text}`, file: null, line: null }
  ));
}
