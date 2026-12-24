/** Turns PostScript figures into PDF, when a TeX program calls Ghostscript or epstopdf for that. */
import { PROJECT, runTex, type TexLibrary } from "./system.ts";

type Conversion = { options: string; source: Uint8Array; pdf: Uint8Array | null };

const SOURCE = `${PROJECT}/figure.eps`;
const RESULT = `${PROJECT}/figure.pdf`;
/** Where Ghostscript finds what `build-tex.mjs` puts under `/gs`. */
export const GS_ENVIRONMENT = { GS_LIB: "/gs/Resource/Init:/gs/Resource/Font:/gs/iccprofiles" };
/** What epstopdf asks Ghostscript for. */
const EPSTOPDF = [
  "-q", "-dSAFER", "-dNOPAUSE", "-dBATCH", "-dCompatibilityLevel=1.5", "-sDEVICE=pdfwrite", "-dPDFSETTINGS#/prepress",
  "-dMaxSubsetPct=100", "-dSubsetFonts=true", "-dEmbedAllFonts=true", "-dAutoRotatePages#/None"
];
/** Figures and their conversions are forgotten when they take more memory than this. */
const MAX_BYTES = 200_000_000;

export class Figures {
  private readonly module: (name: string) => WebAssembly.Module;
  private readonly library: TexLibrary;
  private readonly environment: Record<string, string>;
  /** The one that was used last comes last. */
  private known: Conversion[] = [];

  constructor(
    { module, library, environment }: {
      module: (name: string) => WebAssembly.Module; library: TexLibrary; environment: Record<string, string>;
    }
  ) {
    this.module = module;
    this.library = library;
    this.environment = environment;
  }

  /** The files that a command writes, or null when it is another one or fails. */
  run(command: string, read: (path: string) => Uint8Array | null, now: number): Map<string, Uint8Array> | null {
    const [program, ...words] = wordsOf(command);
    const option = (start: string) => words.find((word) => word.startsWith(start))?.slice(start.length);
    let result: string | undefined;
    let options: string[];
    let source: Uint8Array | null;
    if (program === "repstopdf" || program === "epstopdf") {
      const name = words.find((word) => !word.startsWith("-"));
      result = option("--outfile=") ?? name?.replace(/\.[^./]*$/, "").concat(".pdf");
      options = EPSTOPDF;
      source = name === undefined ? null : read(name);
      source &&= onItsOwnPage(source);
    } else if (program === "gs") {
      const start = words.findIndex((word) => !word.startsWith("-"));
      result = option("-sOutputFile=");
      options = words.slice(0, start).filter((word) => !word.startsWith("-sOutputFile="));
      source = start < 0 ? null : read(words[start]);
    } else {
      return null;
    }
    const pdf = result && source && this.convert(options, source, now);
    return pdf ? new Map([[result!, pdf]]) : null;
  }

  private convert(options: string[], source: Uint8Array, now: number) {
    const wanted = options.join(" ");
    const index = this.known.findIndex((one) => one.options === wanted && sameBytes(one.source, source));
    let [found] = index < 0 ? [] : this.known.splice(index, 1);
    if (!found) {
      const { exitCode, outputs } = runTex(this.module("gs"), this.library, {
        arguments: ["/bin/gs", ...options, `-sOutputFile=${RESULT}`, SOURCE, "-c", "quit"],
        environment: { ...this.environment, ...GS_ENVIRONMENT },
        inputs: new Map([[SOURCE, source]]),
        now
      });
      const pdf = outputs.get(RESULT);
      found = { options: wanted, source, pdf: exitCode === 0 && pdf?.length ? pdf : null };
    }
    this.known.push(found);
    let bytes = 0;
    const first = this.known.findLastIndex(({ source, pdf }) => (bytes += source.length + (pdf?.length ?? 0)) > MAX_BYTES);
    this.known = this.known.slice(Math.min(first + 1, this.known.length - 1));
    return found.pdf;
  }
}

/** The words of a command. Those with special characters are in quotes. */
export function wordsOf(command: string) {
  return Array.from(command.matchAll(/(?:'[^']*'|"[^"]*"|[^\s'"])+/g), ([word]) => word.replace(/'([^']*)'|"([^"]*)"/g, "$1$2"));
}

/**
 * Moves a figure to the corner of a page that is as large as the figure, as epstopdf does. That script
 * is by Sebastian Rahtz, Heiko Oberdiek and others.
 */
export function onItsOwnPage(source: Uint8Array) {
  let bytes = source;
  if (bytes.length > 30 && [0xc5, 0xd0, 0xd3, 0xc6].every((byte, index) => bytes[index] === byte)) {
    // The PostScript is only a part of files that also have a picture of it for the screen.
    const view = new DataView(bytes.buffer, bytes.byteOffset);
    const start = view.getUint32(4, true);
    bytes = bytes.subarray(start, start + view.getUint32(8, true));
  }
  const top = latin1(bytes.subarray(0, 2048));
  const printer = /^\x1b%-12345X(?:@PJL[^\r\n]*\r?\n)+/.exec(top);
  bytes = bytes.subarray(printer?.[0].length ?? Math.max(top.indexOf("%!"), 0));
  const [lf, cr] = [bytes.indexOf(10), bytes.indexOf(13)];
  const end = cr > 0 && (lf < 0 || lf > cr + 1) ? 13 : 10;
  const newline = String.fromCharCode(end);
  let position = 0;
  const next = () => {
    const found = bytes.indexOf(end, position);
    const line = bytes.subarray(position, found < 0 ? bytes.length : found + 1);
    position += line.length;
    return line;
  };
  const header = [next()];
  let moved = false;
  while (header[0][0] === 37 && position < bytes.length) {
    const line = next();
    const text = latin1(line.subarray(0, 400));
    if (!text.trim()) {
      continue;
    }
    if (!text.startsWith("%") || text.startsWith("%%EndComments")) {
      header.push(line);
      break;
    }
    let box = boxOf(text);
    const atEnd = /^%%BoundingBox:\s*\(atend\)/.test(text);
    if (atEnd) {
      const back = position;
      while (!box && position < bytes.length) {
        box = boxOf(latin1(next().subarray(0, 400)));
      }
      position = back;
    }
    if (box) {
      const [left, bottom, right, above] = box;
      const [width, height] = [right - left, above - bottom].map((size) => Number(size.toPrecision(15)));
      header.push(new TextEncoder().encode([
        `%%BoundingBox: 0 0 ${width} ${height}`, `<< /PageSize [${width} ${height}] >> setpagedevice`,
        `gsave ${-left} ${-bottom} translate`, ""
      ].join(newline)));
      moved = true;
    }
    if (box || atEnd) {
      break;
    }
    header.push(line);
  }
  const parts = [...header, bytes.subarray(position), new TextEncoder().encode(moved ? `${newline}grestore${newline}` : "")];
  const result = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let filled = 0;
  for (const part of parts) {
    result.set(part, filled);
    filled += part.length;
  }
  return result;
}

function boxOf(line: string) {
  const [, ...numbers] = /^%%BoundingBox:\s*([\deE.-]+)\s+([\deE.-]+)\s+([\deE.-]+)\s+([\deE.-]+)/.exec(line) ?? [];
  return numbers.length ? numbers.map((number) => Number(number) || 0) : null;
}

function latin1(bytes: Uint8Array) {
  return String.fromCharCode(...bytes);
}

function sameBytes(left: Uint8Array, right: Uint8Array) {
  return left === right || (left.length === right.length && left.every((byte, index) => byte === right[index]));
}

/** Whether TeX is likely to need Ghostscript for a figure of the project. */
export function usesGhostscript(names: string[]) {
  const all = new Set(names);
  return names.some((name) => {
    const [, stem] = /^(.*)\.(?:eps|epsf|ps)$/i.exec(name) ?? [];
    return stem !== undefined && ![".pdf", ".png", ".jpg", "-eps-converted-to.pdf"].some((end) => all.has(stem + end));
  });
}
