/** The programs that make PDF from LaTeX, and which one of them a document needs. */
import { decode, manifestOf, toplevelsOf } from "./project.ts";

export type TexProgram = "pdflatex" | "xelatex" | "lualatex" | "latex";

type Recipe = {
  title: string;
  /** The engine, by the name of its file. */
  engine: string;
  arguments: string[];
  /** Make PDF from the output of an engine that does not write it on its own, one after the other. */
  converters: Converter[];
};

type Converter = {
  program: string;
  /** The extensions of the files that it reads and writes. */
  from: string;
  to: string;
  arguments: (from: string, to: string) => string[];
};

export const PROGRAMS: Record<TexProgram, Recipe> = {
  pdflatex: { title: "pdfLaTeX", engine: "pdftex", arguments: [], converters: [] },
  xelatex: {
    title: "XeLaTeX",
    engine: "xetex",
    arguments: ["-no-pdf"],
    converters: [{ program: "xdvipdfmx", from: "xdv", to: "pdf", arguments: (from, to) => ["-o", to, from] }]
  },
  lualatex: { title: "LuaLaTeX", engine: "luahbtex", arguments: [], converters: [] },
  latex: {
    title: "LaTeX with dvips",
    engine: "pdftex",
    arguments: [],
    converters: [
      { program: "dvips", from: "dvi", to: "ps", arguments: (from, to) => ["-q", "-o", to, from] },
      {
        program: "gs",
        from: "ps",
        to: "pdf",
        // As ps2pdf calls it.
        arguments: (from, to) => [
          "-dSAFER", "-dCompatibilityLevel=1.4", "-q", "-dNOPAUSE", "-dBATCH", "-sDEVICE=pdfwrite", `-sOutputFile=${to}`, from
        ]
      }
    ]
  }
};

/** Packages that write other commands into the output for dvips than for pdfLaTeX. */
const DRIVEN = new Set(["color", "graphics", "graphicx", "hyperref", "xcolor"]);

export const isTexProgram = (name: string): name is TexProgram => Object.hasOwn(PROGRAMS, name);

/**
 * The folder in which the engine works. It is that of the document, as for someone who calls the
 * engine by hand, but arXiv compiles documents that a manifest names from the root.
 */
export function folderOf(files: Record<string, Uint8Array>, entry: string): string[] {
  return toplevelsOf(files).includes(entry) ? [] : entry.split("/").slice(0, -1);
}

/** The program for a document that does not tell it, and the setup that needs it. */
export type Discovered = { program: TexProgram; setup: unknown[] };

/** The same rules as in `crates/latexd`: what the project tells, what a build has shown, or the most likely one. */
export function programOf(
  files: Record<string, Uint8Array>, entry: string, discovered: Discovered | null = null
): TexProgram {
  const told = toldProgram(files, entry);
  if (told || !discovered) {
    return told ?? "pdflatex";
  }
  const setup = setupOf(files, entry);
  const same = setup.length === discovered.setup.length && setup.every((part, at) => part === discovered.setup[at]);
  return same ? discovered.program : "pdflatex";
}

/** Reads in the log of a build with `program` that the document needs another one. */
export function discover(
  files: Record<string, Uint8Array>, entry: string, log: string, program: TexProgram
): Discovered | null {
  const needed = toldProgram(files, entry) ? null : neededProgram(log, program);
  return needed && { program: needed, setup: setupOf(files, entry) };
}

/** A manifest, a comment in the document, or its packages. */
function toldProgram(files: Record<string, Uint8Array>, entry: string) {
  const { compiler, process } = manifestOf(files);
  const declared = named(String(compiler ?? process?.compiler ?? ""));
  const source = files[entry] ? decode(files[entry]).text : "";
  return declared ?? declaredIn(source) ?? requiredBy(source);
}

/** What decides about the program. Files are never changed in place. */
function setupOf(files: Record<string, Uint8Array>, entry: string): unknown[] {
  const [preamble] = (files[entry] ? decode(files[entry]).text : "").split("\\begin{document}");
  return [entry, preamble, ...Object.keys(files).filter((name) => /\.(sty|cls)$/.test(name)).sort().map((name) => files[name])];
}

function neededProgram(log: string, program: TexProgram): TexProgram | null {
  // TeX breaks lines anywhere.
  const said = log.replace(/\s+/g, "");
  if (program === "pdflatex" && /packagerequireseitherXeTeX|XeTeXorLuaTeXisrequired|Cannotberunwithpdf/.test(said)) {
    return "xelatex";
  }
  if (["pdflatex", "xelatex"].includes(program)
    && /LuaTeXisrequired|LuaLaTeXismandatory|\\ifnum\\luatexversion/.test(said)) {
    return "lualatex";
  }
  if (program !== "pdflatex") {
    return null;
  }
  if (/XeTeXisrequired|packagerequiresXeTeX|onlywithXeTeX/.test(said)) {
    return "xelatex";
  }
  return /WrongDVImodedriveroption`(dvips|hypertex)'|Unknowngraphicsextension:\.(EPS|ps)\./.test(said) ? "latex" : null;
}

function named(name: string): TexProgram | undefined {
  const programs: Record<string, TexProgram> = {
    pdflatex: "pdflatex", latex: "latex", latexdvips: "latex", latexdvipsps2pdf: "latex",
    xelatex: "xelatex", lualatex: "lualatex"
  };
  return programs[name.toLowerCase().replace(/[^a-z0-9]/g, "")];
}

/** A line such as `% !TeX program = xelatex` near the top. */
function declaredIn(source: string) {
  for (const line of source.split("\n", 20)) {
    const declared = /^\s*%\s*!\s*tex\s*(?:ts-)?program\s*=\s*(.*)$/i.exec(line);
    const program = declared && named(declared[1]);
    if (program) {
      return program;
    }
  }
  return null;
}

/** Packages for LuaTeX with names that do not begin with `lua`. */
const FOR_LUATEX = new Set([
  "combofont", "emojicite", "gitinfo-lua", "linebreaker", "nodetree", "odsfile", "penlightplus",
  "piton", "placeat", "pyluatex", "scikgtex", "selnolig", "showhyphenation", "showkerning",
  "spacekern", "SympyCalc", "truthtable", "unitconv", "yamlvars"
]);
/** The first two also work with others. */
const needsLuatex = (name: string) => /^lua(?!tex85$|inputenc$)/.test(name) || FOR_LUATEX.has(name);

/**
 * Packages and options that do not work with pdfLaTeX. Documents that test for the engine are meant for
 * several.
 */
function requiredBy(source: string): TexProgram | null {
  const [preamble] = source.replace(/(^|[^\\])%.*/g, "$1").split("\\begin{document}");
  if (/\\if(pdftex|xetex|luatex|tutex|pdf|engine)/i.test(preamble)) {
    return null;
  }
  const packages = new Set<string>();
  let dvips = false;
  // Classes of LuaTeX-ja have names like `ltjsarticle`.
  let luatex = /\\(directlua|luadirect|luaexec)\b/.test(preamble);
  const words = (list = "") => list.split(",").map((word) => word.trim());
  for (const [, command, options, names] of preamble.matchAll(
    /\\(usepackage|RequirePackage|documentclass)\s*(?:\[([^\]]*)\]\s*)?\{([^{}]*)\}/g
  )) {
    for (const name of words(names)) {
      if (command === "documentclass") {
        luatex ||= name.startsWith("ltj");
      } else {
        packages.add(name);
      }
    }
    dvips ||= words(options).includes("dvips")
      && (command === "documentclass" || words(names).some((name) => DRIVEN.has(name)));
  }
  const loads = (...names: string[]) => names.some((name) => packages.has(name));
  if (luatex || Array.from(packages).some(needsLuatex)) {
    return "lualatex";
  }
  if (loads("fontspec", "unicode-math", "mathspec", "xltxtra", "xeCJK")) {
    return "xelatex";
  }
  if (loads("auto-pst-pdf", "pst-pdf", "pstricks-pdf", "pdftricks", "pdftricks2", "pstool")) {
    return null;
  }
  return dvips || Array.from(packages).some((name) => /^pst(ricks$|-)/.test(name)) ? "latex" : null;
}

/** Whether a document is likely to need Biber for its bibliography. */
export function usesBiber(files: Record<string, Uint8Array>) {
  const names = Object.keys(files);
  return names.some((name) => /\.bib$/i.test(name)) && names.some((name) => {
    const source = /\.(tex|ltx|sty|cls)$/i.test(name) ? decode(files[name]).text : "";
    return /\\(?:usepackage|RequirePackage)[^{}]*\{[^{}]*\bbiblatex\b/.test(source) && !/backend\s*=\s*\{?bibtex/.test(source);
  });
}
