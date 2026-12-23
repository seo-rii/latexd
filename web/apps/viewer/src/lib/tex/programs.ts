/** The programs that make PDF from LaTeX, and which one of them a document needs. */
import { decode, manifestOf, toplevelsOf } from "./project.ts";

export type TexProgram = "pdflatex" | "xelatex" | "lualatex";

type Recipe = {
  title: string;
  /** The engine, by the name of its file. */
  engine: string;
  arguments: string[];
  /** Makes PDF from the output of an engine that does not write it on its own. */
  converter?: { program: string; extension: string };
};

export const PROGRAMS: Record<TexProgram, Recipe> = {
  pdflatex: { title: "pdfLaTeX", engine: "pdftex", arguments: [] },
  xelatex: {
    title: "XeLaTeX",
    engine: "xetex",
    arguments: ["-no-pdf"],
    converter: { program: "xdvipdfmx", extension: "xdv" }
  },
  lualatex: { title: "LuaLaTeX", engine: "luahbtex", arguments: [] }
};

export const isTexProgram = (name: string): name is TexProgram => Object.hasOwn(PROGRAMS, name);

/**
 * The folder in which the engine works. It is that of the document, as for someone who calls the
 * engine by hand, but arXiv compiles documents that a manifest names from the root.
 */
export function folderOf(files: Record<string, Uint8Array>, entry: string): string[] {
  return toplevelsOf(files).includes(entry) ? [] : entry.split("/").slice(0, -1);
}

/** The same rules as in `crates/tex-world`: a manifest, a comment in the document, or its packages. */
export function programOf(files: Record<string, Uint8Array>, entry: string): TexProgram {
  const { compiler, process } = manifestOf(files);
  const declared = named(String(compiler ?? process?.compiler ?? ""));
  if (declared) {
    return declared;
  }
  const source = files[entry] ? decode(files[entry]).text : "";
  return declaredIn(source) ?? requiredBy(source) ?? "pdflatex";
}

function named(name: string): TexProgram | undefined {
  const programs: Record<string, TexProgram> = {
    pdflatex: "pdflatex", latex: "pdflatex", latexdvips: "pdflatex", latexdvipsps2pdf: "pdflatex",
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

/** Packages that stop with an error in pdfLaTeX. Documents that test for the engine are meant for several. */
function requiredBy(source: string): TexProgram | null {
  const [preamble] = source.replace(/(^|[^\\])%.*/g, "$1").split("\\begin{document}");
  if (/\\if(pdftex|xetex|luatex|tutex|pdf|engine)/i.test(preamble)) {
    return null;
  }
  const packages = new Set(Array.from(
    preamble.matchAll(/\\(?:usepackage|RequirePackage)\s*(?:\[[^\]]*\]\s*)?\{([^{}]*)\}/g),
    ([, names]) => names.split(",").map((name) => name.trim())
  ).flat());
  const loads = (...names: string[]) => names.some((name) => packages.has(name));
  if (loads("luacode", "luatexja", "luatexja-fontspec", "luamplib")) {
    return "lualatex";
  }
  return loads("fontspec", "unicode-math", "mathspec", "xltxtra", "xeCJK") ? "xelatex" : null;
}

/** Whether a document is likely to need Biber for its bibliography. */
export function usesBiber(files: Record<string, Uint8Array>) {
  const names = Object.keys(files);
  return names.some((name) => /\.bib$/i.test(name)) && names.some((name) => {
    const source = /\.(tex|ltx|sty|cls)$/i.test(name) ? decode(files[name]).text : "";
    return /\\(?:usepackage|RequirePackage)[^{}]*\{[^{}]*\bbiblatex\b/.test(source) && !/backend\s*=\s*\{?bibtex/.test(source);
  });
}
