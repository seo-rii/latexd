import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { TexEngine } from "../src/lib/tex/engine.ts";
import { PackedLibrary, type TexIndex } from "../src/lib/tex/library.ts";
import { SyncTex } from "../src/lib/tex/synctex.ts";

// Needs pdfTeX and the packs, which `web/tex/README.md` tells how to make.
const viewer = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const assets = process.env.LATEXD_TEX_ASSETS ?? path.join(viewer, "static/tex");
const missing = !existsSync(path.join(assets, "index.json"));
if (missing && process.env.LATEXD_REQUIRE_TEX_ASSETS) {
  throw new Error(`no index.json in ${assets}`);
}

const NOW = 1_700_000_000_000;
const example = path.join(viewer, "src/lib/tex/example");
const paper = Object.fromEntries(readdirSync(example).map((name) => (
  [name, new Uint8Array(readFileSync(path.join(example, name)))]
)));

function load() {
  const file = (name: string) => new Uint8Array(readFileSync(path.join(assets, name)));
  const index = JSON.parse(readFileSync(path.join(assets, "index.json"), "utf8")) as TexIndex & {
    engine: { name: string }; bibtex: { name: string }; environment: Record<string, string>;
  };
  const library = new PackedLibrary(index, file);
  const tex = new WebAssembly.Module(file(index.engine.name));
  const bibtex = new WebAssembly.Module(file(index.bibtex.name));
  return () => new TexEngine({
    tex, bibtex: () => bibtex, library, environment: { ...index.environment, SOURCE_DATE_EPOCH: String(NOW / 1000) }
  });
}

/** The identifier of a PDF depends on the time of the run. */
const stable = (pdf: Uint8Array | null) => (
  Buffer.from(pdf ?? []).toString("latin1").replace(/\/ID \[<[0-9A-F]+> <[0-9A-F]+>\]/, "")
);
const change = (files: typeof paper, name: string, from: string, to: string) => {
  const text = new TextDecoder().decode(files[name]);
  assert.ok(text.includes(from), `${name} contains ${from}`);
  return { ...files, [name]: new TextEncoder().encode(text.replace(from, () => to)) };
};

test("edits continue from a checkpoint and give the PDF of a complete build", { skip: missing }, () => {
  const create = load();
  const engine = create();
  const first = engine.build(paper, "main.tex", NOW);
  assert.deepEqual(first.messages, []);
  assert.equal(first.runs[0].line, null);
  let files = paper;
  for (const [name, from, to, continues] of [
    ["main.tex", "write a new sentence", "write another new sentence", true],
    ["main.tex", "\\section{Formulas}", "\\section{Some Formulas}\\label{sec:new}", true],
    ["main.tex", "\\sqrt{2\\pi}", "\\sqrt{2\\pi}\\undefinedcommand", true],
    ["main.tex", "\\undefinedcommand", "", true],
    ["main.tex", "\\cite{knuth1986}", "\\cite{knuth1986,lamport1994}", true],
    ["references.bib", "Knuth", "D. E. Knuth", true],
    ["main.tex", "[11pt]", "[12pt]", false],
    ["main.tex", "\\end{document}", "More text.\n\\end{document}", true]
  ] as const) {
    files = change(files, name, from, to);
    const edited = engine.build(files, "main.tex", NOW);
    const clean = create().build(files, "main.tex", NOW);
    assert.ok(edited.pdf?.length, to);
    assert.equal(stable(edited.pdf) === stable(clean.pdf), true, `the PDF after ${to || "the correction"}`);
    assert.deepEqual(edited.messages, clean.messages);
    assert.equal(edited.runs[0].line !== null, continues, `continued after ${to || "the correction"}`);
    assert.equal(edited.messages.some(({ severity }) => severity === "error"), to.includes("undefinedcommand"));
  }
});

test("errors and pages lead to files of the project", { skip: missing }, () => {
  const engine = load()();
  const files = {
    "paper/main.tex": new TextEncoder().encode([
      "\\documentclass{article}", "\\begin{document}", "\\input{../shared/text}", "\\end{document}"
    ].join("\n")),
    "shared/text.tex": new TextEncoder().encode("First line.\n\nSecond \\wrong line.\n")
  };
  const { messages, synctex, pdf } = engine.build(files, "paper/main.tex", NOW);
  assert.ok(pdf);
  assert.deepEqual(messages, [
    { severity: "error", text: "Undefined control sequence.", file: "shared/text.tex", line: 3 }
  ]);
  const places = new SyncTex(new TextDecoder().decode(synctex!));
  const source = engine.engineSource({ file: "shared/text.tex", line: 3 })!;
  const place = places.place(source.file, source.line)!;
  assert.equal(place.page, 1);
  assert.deepEqual(
    engine.projectSource(places.source({ page: 1, x: place.x + 40, y: place.y + 3 })!),
    { file: "shared/text.tex", line: 3 }
  );
});

test("a file is found when its name is written in another case, and a better one takes its place", { skip: missing }, () => {
  const engine = load()();
  const encode = (text: string) => new TextEncoder().encode(text);
  const lines = Array.from({ length: 60 }, (_, index) => `Paragraph ${index}.\n`).join("\n");
  const files: Record<string, Uint8Array> = {
    "main.tex": encode(`\\documentclass{article}\n\\begin{document}\n\\input{Parts/One}\n${lines}\n\\end{document}`),
    "Parts/one.tex": encode("Lower case.")
  };
  const find = (build: ReturnType<typeof engine.build>) => (
    /\(\.\/Parts\/([Oo]ne\.tex)/.exec(build.log)?.[1]
  );
  const first = engine.build(files, "main.tex", NOW);
  assert.deepEqual([first.messages, find(first)], [[], "one.tex"]);
  assert.equal(engine.build({ ...files }, "main.tex", NOW).runs[0].line !== null, true);
  const second = engine.build({ ...files, "Parts/One.tex": encode("Upper case.") }, "main.tex", NOW);
  assert.deepEqual([second.messages, find(second)], [[], "One.tex"]);
});

test("a missing package is reported", { skip: missing }, () => {
  const { pdf, messages } = load()().build({
    "main.tex": new TextEncoder().encode("\\documentclass{article}\n\\usepackage{nosuchpackage}\n\\begin{document}x\\end{document}")
  }, "main.tex", NOW);
  assert.equal(pdf, null);
  assert.match(messages[0].text, /File `nosuchpackage\.sty' not found/);
});
