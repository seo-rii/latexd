/**
 * Keeps pictures that take long, so that a draft can show the pages behind them.
 *
 * The final document is always typeset completely. Before that takes its time, another run shows
 * the pictures of an earlier revision instead of drawing them again. The daemon does the same, see
 * `crates/tex-native-session/src/pictures.rs`. The commands of TeX for it are in `CODE`.
 */
import { CARRIED, stillValid, type Checkpoint, type TexInputs } from "./system.ts";

/** The engine worked for long after it had read a file up to `end`. */
export type SlowLine = { path: string; end: number; start: number; milliseconds: number; text: string };

type Picture = { file: string; page: number; size: string[]; milliseconds: number };

/** Part of the library of TeX. */
export const CODE = "/texmf-var/latexd/pictures.tex";
/** The files of such a run. The engine sees them next to its own. */
const FOLDER = "/pictures";
const NEW_CODE = `${FOLDER}/code.tex`;
/** Pictures that take less are typeset in every draft. */
const LEAST_MS = 10;
/** Less than this is not worth a run. */
export const WORTHWHILE_MS = 400;
/** Lines that take less are not noted. */
export const SLOW_LINE_MS = 20;
const MAX_FILES = 12;

/** Environments that the commands of TeX know. */
const PICTURE = /\\(begin|end)\{(tikzpicture|tikzcd|circuitikz|quantikz|forest)\}/g;
/** Commands that may change pictures elsewhere. */
const SETTINGS = new RegExp(`\\\\(?:(?:${[
  "[egx]?def", "let", "global", "csname", "catcode", "input", "include", "colorlet"
].join("|")})(?![A-Za-z])|(?!(?:tikz|newline|newpage|newblock)(?![A-Za-z]))(?:${[
  "tikz", "pgf", "usetikz", "usepgf", "set", "define", "new", "renew", "provide", "Declare", "New", "Renew", "Provide"
].join("|")}))`);
const TEXT = /\.(tex|ltx|tikz|pgf|bib|bbl)$/i;
/** Environments that do not collect their contents and can contain any command. */
const ORDINARY = new RegExp(`^(${[
  "document", "abstract", "figure", "table", "wrapfigure", "wraptable", "subfigure", "minipage", "center", "flushleft",
  "flushright", "itemize", "enumerate", "description", "quote", "quotation", "small", "footnotesize", "appendix",
  "appendices", "multicols"
].join("|")})\\*?$`);
const VERBATIM = /^(verbatim|Verbatim|lstlisting|minted|comment|filecontents)/;
/** The run reads the commands once, as soon as the document has begun. */
const LINE = "\\ifcsname AddToHook\\endcsname\\AddToHook{begindocument/end}{"
  + "\\ifcsname latexd@log\\endcsname\\else"
  + `\\csname @@input\\endcsname\\detokenize{"${NEW_CODE}"}\\relax\\fi}\\fi%\n`;

export class Pictures {
  private stored = new Map<string, Picture>();
  private files = new Map<string, Uint8Array>();
  private made = 0;
  /** What had been read when the document began. All pictures depend on it. */
  private preamble: Checkpoint | null = null;
  /** Places that took long, and that a recording has seen. */
  private seen = new Set<string>();

  /** Time that a run does not need which shows all pictures once. */
  get saved() {
    return Array.from(this.stored.values()).reduce((sum, { milliseconds }) => sum + milliseconds, 0);
  }

  /** Forgets the pictures if they may look different in the files of `after`, with what TeX has `written`. */
  update(before: TexInputs, after: TexInputs, written: TexInputs) {
    const changed = Array.from(after).filter(([path, bytes]) => before.get(path) !== bytes);
    if (
      (this.preamble && !stillValid(this.preamble, new Map([...after, ...written])))
      || changed.some(([path, bytes]) => {
        const old = before.get(path);
        return old ? changesPictures(path, old, bytes) : !TEXT.test(path);
      })
    ) {
      this.stored.clear();
      this.files.clear();
      this.seen.clear();
      this.preamble = null;
    }
  }

  /** Places that took long since `begin`, if a new recording may find pictures there. */
  unseen(lines: SlowLine[], begin: number, inputs: TexInputs) {
    let milliseconds = 0;
    const places: string[] = [];
    for (const { path, end, start, milliseconds: spent } of lines) {
      const bytes = inputs.get(path);
      if (start < begin || !bytes) {
        continue;
      }
      const place = placeOf(latin1(bytes.subarray(0, end)));
      if (!this.seen.has(place)) {
        milliseconds += spent;
      }
      places.push(place);
    }
    const draws = () => Array.from(inputs).some(([path, bytes]) => (
      TEXT.test(path) && /tikz|\{forest\}/.test(latin1(bytes))
    ));
    return milliseconds >= WORTHWHILE_MS && draws() ? places : null;
  }

  /**
   * The inputs of a run that goes on at a checkpoint, and either records pictures or shows them.
   * Null if there is no place where it could read its commands.
   */
  inputs(from: Checkpoint, inputs: TexInputs, commands: Uint8Array, record: boolean) {
    const places = placesToRead(from, inputs);
    if (!places.length) {
      return null;
    }
    const setup = [
      `${latin1(commands)}${record ? `\\latexd@recording{0}{${LEAST_MS}}` : ""}`
    ];
    for (const file of this.files.keys()) {
      setup.push(`\\latexd@pdf{${file}}`);
      for (const [key, picture] of this.stored) {
        if (picture.file === file) {
          setup.push(`\\latexd@stored{${[key, picture.page, ...picture.size].join("}{")}}`);
        }
      }
    }
    setup.push("\\latexd@install", "");
    const result = new Map([...inputs, ...this.files, [NEW_CODE, bytesOf(setup.join("\n"))]]);
    const line = bytesOf(LINE);
    for (const [path, position] of places) {
      const bytes = inputs.get(path)!;
      const added = new Uint8Array(bytes.length + line.length);
      added.set(bytes.subarray(0, position));
      added.set(line, position);
      added.set(bytes.subarray(position), position + line.length);
      result.set(path, added);
    }
    return result;
  }

  /** Takes in what a run has recorded. `pdf` has a page for each picture. */
  add(pdf: Uint8Array | null, log: Uint8Array | undefined, places: string[], preamble: Checkpoint) {
    for (const place of places) {
      this.seen.add(place);
    }
    // Only what it has read matters, except for files of the run before.
    const reads = new Map(Array.from(preamble.reads).filter(([path]) => !CARRIED.test(path)));
    this.preamble ??= { ...preamble, reads, memory: [], outputs: new Map(), descriptors: [] };
    if (!pdf || !log) {
      return;
    }
    const file = `${FOLDER}/${this.made += 1}.pdf`;
    let found = false;
    for (const [, key, page, width, height, depth, milliseconds] of latin1(log).matchAll(
      /^latexd-picture:([0-9A-Fa-f]{32}):(\d+):([-\d.]+pt):([-\d.]+pt):([-\d.]+pt):(\d+)$/gm
    )) {
      this.stored.set(key, {
        file, page: Number(page), size: [width, height, depth], milliseconds: Number(milliseconds)
      });
      found = true;
    }
    if (found) {
      this.files.set(file, pdf);
    }
    const [oldest] = this.files.keys();
    if (this.files.size > MAX_FILES) {
      this.files.delete(oldest);
      for (const [key, picture] of this.stored) {
        if (picture.file === oldest) {
          this.stored.delete(key);
        }
      }
      // The document may still have them, and is then recorded again.
      this.seen.clear();
    }
  }
}

/** Whether a run has read the commands and could use them. */
export function installed(log: Uint8Array | undefined) {
  return /^latexd-picture:installed$/m.test(latin1(log ?? new Uint8Array()));
}

function latin1(bytes: Uint8Array) {
  return new TextDecoder("latin1").decode(bytes);
}

function bytesOf(text: string) {
  return Uint8Array.from(text, (character) => character.charCodeAt(0));
}

/** Whether the lines that differ may set something for later pictures. */
export function changesPictures(path: string, before: Uint8Array, after: Uint8Array) {
  if (!TEXT.test(path)) {
    return true;
  }
  const shorter = Math.min(before.length, after.length);
  let start = 0;
  while (start < shorter && before[start] === after[start]) {
    start += 1;
  }
  let same = 0;
  while (same < shorter - start && before[before.length - 1 - same] === after[after.length - 1 - same]) {
    same += 1;
  }
  return [before, after].some((bytes) => {
    const text = latin1(bytes);
    const end = text.indexOf("\n", bytes.length - same);
    return SETTINGS.test(text.slice(text.lastIndexOf("\n", start - 1) + 1, end < 0 ? undefined : end));
  });
}

/**
 * The part of the text before a slow place that tells it from others: the picture that ends there,
 * or else the last line.
 */
export function placeOf(text: string) {
  const line = text.trimEnd().lastIndexOf("\n") + 1;
  let start = line;
  const open = new Map<string, number>();
  for (const { 1: command, 2: name, index } of text.matchAll(PICTURE)) {
    if (command === "begin") {
      open.set(name, index);
    } else if (index < line) {
      open.delete(name);
    }
  }
  for (const position of open.values()) {
    start = Math.min(start, position);
  }
  return text.slice(start);
}

/**
 * Where a run may read a new line first, if it continues at a checkpoint: neither in an argument
 * nor where a table, a formula or a picture is made.
 */
function placesToRead({ reads }: Checkpoint, inputs: TexInputs) {
  const within: [string, number][] = [];
  const between: [string, number][] = [];
  for (const [path, { until, toEnd }] of reads) {
    const bytes = inputs.get(path);
    const place = bytes && !toEnd && TEXT.test(path) ? firstPlace(latin1(bytes), until) : null;
    if (place !== null) {
      (place === until ? between : within).push([path, place]);
    }
  }
  // If one input is in the middle of something, those that it has read are too.
  return within.length ? within : between;
}

/** The first beginning of a line from `position` on that is not inside of anything special. */
export function firstPlace(text: string, position: number): number | null {
  const tokens = /%[^\n]*\n?|\\begin\{([A-Za-z0-9]+\*?)\}|\\end\{([A-Za-z0-9]+\*?)\}|\\verb\*?([^A-Za-z\s])[^\n]*?\3|\\[^]|[{}\n]/g;
  const open: string[] = [];
  let depth = 0;
  // Only a comment and the end of a line can come before the beginning of a line.
  const isPlace = (index: number) => (
    index >= position && depth === 0 && !open.length && (index === 0 || text[index - 1] === "\n")
  );
  if (isPlace(0)) {
    return 0;
  }
  for (let token = tokens.exec(text); token; token = tokens.exec(text)) {
    const [all, begun, ended] = token;
    if (all === "{") {
      depth += 1;
    } else if (all === "}") {
      depth = Math.max(depth - 1, 0);
    } else if (begun && depth === 0) {
      if (VERBATIM.test(begun)) {
        const end = text.indexOf(`\\end{${begun}}`, tokens.lastIndex);
        if (end < 0) {
          return null;
        }
        tokens.lastIndex = end + begun.length + 6;
      } else if (!ORDINARY.test(begun)) {
        open.push(begun);
      }
    } else if (ended && depth === 0 && open.at(-1) === ended) {
      open.pop();
    } else if (all.endsWith("\n") && isPlace(tokens.lastIndex)) {
      return tokens.lastIndex;
    }
  }
  return isPlace(text.length) ? text.length : null;
}
