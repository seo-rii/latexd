import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

import { getDocument, OPS } from "pdfjs-dist/legacy/build/pdf.mjs";

import { TexEngine, type TexBuild, type TexDraft } from "../src/lib/tex/engine.ts";
import { PackedLibrary, type TexIndex } from "../src/lib/tex/library.ts";
import { PROGRAMS, type TexProgram } from "../src/lib/tex/programs.ts";
import { SyncTex } from "../src/lib/tex/synctex.ts";
import type { TexLibrary } from "../src/lib/tex/system.ts";

// Needs the engines and the packs, which `web/tex/README.md` tells how to make.
const viewer = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const assets = process.env.LATEXD_TEX_ASSETS ?? path.join(viewer, "static/tex");
const missing = !existsSync(path.join(assets, "index.json"));
if (missing && process.env.LATEXD_REQUIRE_TEX_ASSETS) {
  throw new Error(`no index.json in ${assets}`);
}

const NOW = 1_700_000_000_000;
const ALL = Object.keys(PROGRAMS) as TexProgram[];
/** Those that keep pictures of earlier builds. Ghostscript makes a new PDF of everything. */
const KEEPING = ALL.filter((program) => program !== "latex");
const example = path.join(viewer, "src/lib/tex/example");
const paper = Object.fromEntries(readdirSync(example).map((name) => (
  [name, new Uint8Array(readFileSync(path.join(example, name)))]
)));

/** With `wholeMap`, each run reads the font map, as the installed programs do, and does not ask for single fonts. */
function load({ wholeMap = false } = {}) {
  const file = (name: string) => new Uint8Array(readFileSync(path.join(assets, name)));
  const index = JSON.parse(readFileSync(path.join(assets, "index.json"), "utf8")) as TexIndex;
  const packed = new PackedLibrary(index, file);
  const copy = (name: string) => name.replace("/fonts/map/pdftex.map", "/fonts/map/psfonts.map");
  const library: TexLibrary = wholeMap ? {
    size: (name) => packed.size(copy(name)),
    read: (name) => packed.read(copy(name)),
    isDirectory: (name) => packed.isDirectory(name)
  } : packed;
  const environment: Record<string, string> = { ...index.environment, SOURCE_DATE_EPOCH: String(NOW / 1000), FORCE_SOURCE_DATE: "1" };
  if (wholeMap) {
    delete environment.LATEXD_MAP;
  }
  const modules = new Map<string, WebAssembly.Module>();
  const module = (name: string) => {
    const found = modules.get(name) ?? new WebAssembly.Module(file(index.modules[name].name));
    modules.set(name, found);
    return found;
  };
  return () => new TexEngine({ module, library, environment });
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

/** A document with a page for each section, which needs a while to compute. */
function slowPaper(pages: number, slowness: number) {
  const sections = Array.from({ length: pages }, (_, index) => (
    `\\section{Part ${index}}\\label{part:${index}}\nText ${index} of the paper, before page~\\pageref{part:${pages - 1}}.\n\\slow\n\\clearpage\n`
  ));
  return { "main.tex": new TextEncoder().encode([
    "\\documentclass{article}", "\\newcount\\steps",
    `\\newcommand{\\slow}{\\steps=0 \\loop\\ifnum\\steps<${slowness} \\advance\\steps by 1 \\repeat}`,
    "\\begin{document}", ...sections, "\\end{document}", ""
  ].join("\n")) };
}

/** The kinds of the fonts on all pages. */
async function fontTypes(pdf: Uint8Array) {
  const task = getDocument({ data: pdf.slice(), verbosity: 0 });
  const document = await task.promise;
  const types = new Set<string>();
  for (let number = 1; number <= document.numPages; number += 1) {
    const page = await document.getPage(number);
    const { fnArray, argsArray } = await page.getOperatorList();
    fnArray.forEach((operation, index) => {
      if (operation === OPS.setFont) {
        const { isType3Font } = page.commonObjs.get(argsArray[index][0]);
        types.add(isType3Font ? "Type3" : "outlines");
      }
    });
  }
  await task.destroy();
  return Array.from(types);
}

async function pageTexts(pdf: Uint8Array) {
  const task = getDocument({ data: pdf.slice(), verbosity: 0 });
  const document = await task.promise;
  const texts = [];
  for (let number = 1; number <= document.numPages; number += 1) {
    const { items } = await (await document.getPage(number)).getTextContent();
    texts.push(items.map((item) => ("str" in item ? item.str : "")).join(""));
  }
  await task.destroy();
  return texts;
}

for (const program of ALL) {
  test(`edits continue from a checkpoint and give the PDF of a complete build with ${program}`, { skip: missing }, async () => {
    const create = load();
    const engine = create();
    const options = { now: NOW, program };
    const first = (await engine.build(paper, "main.tex", options))!;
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
      const edited = (await engine.build(files, "main.tex", options))!;
      const clean = (await create().build(files, "main.tex", options))!;
      assert.ok(edited.pdf?.length, to);
      assert.equal(stable(edited.pdf) === stable(clean.pdf), true, `the PDF after ${to || "the correction"}`);
      assert.deepEqual(edited.messages, clean.messages);
      assert.equal(edited.runs[0].line !== null, continues, `continued after ${to || "the correction"}`);
      assert.equal(edited.messages.some(({ severity }) => severity === "error"), to.includes("undefinedcommand"));
    }
  });
}

test("pictures of PSTricks are drawn with dvips", { skip: missing }, async () => {
  const create = load();
  const engine = create();
  const options = { now: NOW, program: "latex" } as const;
  const files = (label: string) => ({ "main.tex": new TextEncoder().encode([
    "\\documentclass{article}", "\\usepackage{pst-plot,pst-node}", "\\begin{document}", "Some text.",
    "\\begin{pspicture}(4,4)", "\\psplot{0}{3}{x 57.3 mul sin 2 add}", `\\rput(1,1){\\rnode{a}{${label}}}`,
    "\\rput(3,3){\\rnode{b}{Second}}", "\\ncline{->}{a}{b}", "\\end{pspicture}", "\\end{document}", ""
  ].join("\n")) });
  const curves = async (pdf: Uint8Array) => {
    const task = getDocument({ data: pdf.slice(), verbosity: 0 });
    const { fnArray } = await (await (await task.promise).getPage(1)).getOperatorList();
    await task.destroy();
    return fnArray.filter((operator) => operator === OPS.constructPath).length;
  };
  const first = (await engine.build(files("First"), "main.tex", options))!;
  assert.deepEqual(first.messages, []);
  assert.ok(await curves(first.pdf!) >= 2);
  const edited = (await engine.build(files("Third"), "main.tex", options))!;
  assert.match((await pageTexts(edited.pdf!))[0], /Third.*Second/);
  assert.equal(stable(edited.pdf) === stable((await create().build(files("Third"), "main.tex", options))!.pdf), true);
});

test("LuaTeX draws with MetaPost and goes on behind an error in a picture", { skip: missing }, async () => {
  const picture = (code: string) => `\\begin{mplibcode}\nbeginfig(1);\n${code}\nendfig;\n\\end{mplibcode}`;
  const main = [
    "\\documentclass{article}", "\\usepackage{luamplib}", "\\begin{document}",
    picture("draw fullcircle scaled 2cm withcolor red;\nlabel(btex Inside etex, origin);"),
    picture("draw fullcircle scaled ;"), "Behind.", "\\end{document}"
  ].join("\n");
  const build = (await load()().build({ "main.tex": new TextEncoder().encode(main) }, "main.tex", { now: NOW, program: "lualatex" }))!;
  assert.match((await pageTexts(build.pdf!))[0], /Inside.*Behind/s);
  assert.deepEqual(build.messages.filter(({ severity }) => severity === "error").map(({ line }) => line), [14]);
});

test("LuaTeX does not continue inside of a loop that Lua has started", { skip: missing }, async () => {
  const create = load();
  const engine = create();
  const options = { now: NOW, program: "lualatex" } as const;
  const encode = (text: string) => new TextEncoder().encode(text);
  const files = (last: string) => ({
    "main.tex": encode([
      "\\documentclass{article}", "\\usepackage{luacode}", "\\newtoks\\nested", "\\begin{document}", "First.",
      "\\nested={\\input{part}}", "\\directlua{tex.runtoks('nested')}", "Last.", "\\end{document}"
    ].join("\n")),
    "part.tex": encode(`${Array.from({ length: 40 }, (_, index) => `Line ${index}.\n`).join("\n")}\n${last}\n`)
  });
  assert.deepEqual((await engine.build(files("Old."), "main.tex", options))!.messages, []);
  const edited = (await engine.build(files("New."), "main.tex", options))!;
  assert.match((await pageTexts(edited.pdf!)).join(" "), /Line 39\..*New\..*Last\./);
  assert.equal(stable(edited.pdf) === stable((await create().build(files("New."), "main.tex", options))!.pdf), true);
});

for (const program of ALL) {
  test(`PostScript figures are converted with ${program}`, { skip: missing }, async () => {
    const create = load();
    const engine = create();
    const options = { now: NOW, program };
    const encode = (text: string) => new TextEncoder().encode(text);
    const figure = (text: string) => encode([
      "%!PS-Adobe-3.0 EPSF-3.0", "%%BoundingBox: 100 100 200 150", "%%EndComments",
      `/Helvetica findfont 12 scalefont setfont 110 110 moveto (${text}) show`, "showpage", ""
    ].join("\n"));
    const paper = (last: string) => encode([
      "\\documentclass{article}", "\\usepackage{graphicx}", "\\begin{document}", "First.",
      "\\includegraphics{figures/a.eps}", "Second.", "\\includegraphics[width=5cm]{figures/b}", last, "\\end{document}"
    ].join("\n"));
    let files = { "main.tex": paper("Last."), "figures/a.eps": figure("One"), "figures/b.eps": figure("Two") };
    const check = async (build: TexBuild, expected: RegExp) => {
      assert.deepEqual(build.messages, []);
      assert.match((await pageTexts(build.pdf!)).join(" "), expected);
      const clean = (await create().build(files, "main.tex", options))!;
      assert.equal(stable(build.pdf) === stable(clean.pdf), true, String(expected));
    };
    await check((await engine.build(files, "main.tex", options))!, /First.*One.*Second.*Two.*Last/);
    files = { ...files, "main.tex": paper("End.") };
    await check((await engine.build(files, "main.tex", options))!, /First.*One.*Second.*Two.*End/);
    files = { ...files, "figures/b.eps": figure("Three") };
    await check((await engine.build(files, "main.tex", options))!, /First.*One.*Second.*Three.*End/);
  });
}

for (const program of ALL) {
  test(`fonts without outlines are drawn with ${program}`, { skip: missing }, async () => {
    const create = load();
    const engine = create();
    const options = { now: NOW, program };
    const paper = (text: string) => ({ "main.tex": new TextEncoder().encode([
      "\\documentclass{article}", "\\usepackage{bbm}", "\\begin{document}", "Before $\\mathbbm{1}_A$.", "\\section{Large $\\mathbbm{R}$}",
      text, "\\end{document}"
    ].join("\n")) });
    for (const text of ["First.", "Second.", "In a note\\footnote{Of $\\mathbbm{Z}$.}."]) {
      const { messages, pdf } = (await engine.build(paper(text), "main.tex", options))!;
      assert.deepEqual(messages, []);
      assert.ok((await fontTypes(pdf!)).includes("Type3"), text);
      const clean = (await create().build(paper(text), "main.tex", options))!;
      assert.equal(stable(pdf) === stable(clean.pdf), true, text);
    }
  });
}

for (const program of KEEPING) {
  test(`asking for single fonts gives the PDF of the whole font map with ${program}`, { skip: missing }, async () => {
    // Fonts are replaced, added and removed. The last one has an encoding and shares its name with others.
    const changes = [
      "=cmr10 CMR10 <cmss10.pfb", "+cmtt10 CMTT10 <cmss10.pfb", "+other CMSL10 <cmsl10.pfb", "-cmbx10 CMBX10 <cmbx10.pfb"
    ].map((line) => ({
      pdflatex: `\\pdfmapline{${line}}`,
      lualatex: `\\pdfextension mapline {${line}}`,
      xelatex: `\\special{pdf:mapline ${line.startsWith("-") ? "-cmbx10" : line.replace("=", "")}}`,
      latex: ""
    })[program]);
    const files = { "main.tex": new TextEncoder().encode([
      "\\documentclass{article}", "\\begin{document}", ...changes,
      ...["cmr10", "cmtt10", "cmsl10", "cmbx10", "cmbx12", "ec-lmr10", "ec-qplr", "ptmr8t", "ptmro8t"].map((name) => (
        `{\\font\\x=${name} \\x Text in a font.}\n`
      )),
      "\\end{document}", ""
    ].join("\n")) };
    const [single, whole] = await Promise.all([{}, { wholeMap: true }].map((options) => (
      load(options)().build(files, "main.tex", { now: NOW, program })
    )));
    assert.ok(single!.pdf);
    assert.deepEqual(single!.messages, whole!.messages);
    assert.equal(stable(single!.pdf), stable(whole!.pdf));
    // The font that was removed is drawn by Metafont. xdvipdfmx finds its outlines without the map.
    assert.deepEqual((await fontTypes(single!.pdf!)).sort(), program === "xelatex" ? ["outlines"] : ["Type3", "outlines"]);
  });
}

test("documents that arXiv names are compiled from the root", { skip: missing }, async () => {
  const encode = (text: string) => new TextEncoder().encode(text);
  const files = {
    "00README.json": encode('{"sources":[{"usage":"toplevel","filename":"latex/paper.tex"}]}'),
    "own.sty": encode("\\newcommand\\own{From the root.}"),
    "refs.bib": encode("@book{knuth, author = {Donald E. Knuth}, title = {The TeXbook}, publisher = {AW}, year = 1984}"),
    "latex/text.tex": encode("From the folder."),
    "latex/paper.tex": encode([
      "\\documentclass{article}", "\\usepackage{own}", "\\begin{document}", "\\own \\input{latex/text} \\cite{knuth}",
      "\\bibliographystyle{plain}", "\\bibliography{refs}", "\\end{document}"
    ].join("\n"))
  };
  const { messages, pdf } = (await load()().build(files, "latex/paper.tex", { now: NOW }))!;
  assert.deepEqual(messages, []);
  assert.match((await pageTexts(pdf!)).join(" "), /From the root\.\s*From the folder\.\s*\[1\].*The TeXbook/);
});

test("finished bibliographies are kept without their databases", { skip: missing }, async () => {
  const encode = (text: string) => new TextEncoder().encode(text);
  // RevTeX writes a database for its settings and for footnotes.
  const paper = (notes: boolean) => encode([
    "\\documentclass{article}", ...(notes ? [
      "\\newwrite\\notes", "\\immediate\\openout\\notes=mainNotes.bib",
      "\\immediate\\write\\notes{@misc{note, title={A note}}}", "\\immediate\\closeout\\notes"
    ] : []),
    "\\begin{document}", "\\cite{knuth,lamport,note}", "\\bibliographystyle{own}",
    `\\bibliography{${notes ? "mainNotes,refs" : "refs"}}`, "\\end{document}"
  ].join("\n"));
  const files: Record<string, Uint8Array> = {
    "main.tex": paper(true),
    "main.bbl": encode([
      "\\begin{thebibliography}{2}", "\\bibitem{knuth} Finished entry one.", "\\bibitem{lamport} Finished entry two.",
      "\\end{thebibliography}"
    ].join("\n")),
    "own.bst": encode([
      "ENTRY {title} {} {}", "FUNCTION {misc} {newline$ \"\\bibitem{\" cite$ * \"} \" * write$ title write$ newline$}",
      "FUNCTION {book} {misc}", "READ", "FUNCTION {begin} {\"\\begin{thebibliography}{9}\" write$ newline$}", "EXECUTE {begin}",
      "ITERATE {call.type$}", "FUNCTION {end} {newline$ \"\\end{thebibliography}\" write$ newline$}", "EXECUTE {end}"
    ].join("\n"))
  };
  const engine = load()();
  const text = async (files: Record<string, Uint8Array>) => (
    (await pageTexts((await engine.build(files, "main.tex", { now: NOW }))!.pdf!)).join(" ")
  );
  assert.match(await text(files), /Finished entry two/);
  assert.match(await text({ ...files, "main.tex": paper(false) }), /Finished entry two/);
  const complete = { ...files, "refs.bib": encode("@book{knuth, title={The TeXbook}}") };
  assert.match(await text(complete), /A note.*The TeXbook|The TeXbook.*A note/);
  assert.match(await text(files), /Finished entry two/);
});

test("errors and pages lead to files of the project", { skip: missing }, async () => {
  const engine = load()();
  const files = {
    "paper/main.tex": new TextEncoder().encode([
      "\\documentclass{article}", "\\begin{document}", "\\input{../shared/text}", "\\end{document}"
    ].join("\n")),
    "shared/text.tex": new TextEncoder().encode("First line.\n\nSecond \\wrong line.\n")
  };
  const { messages, synctex, pdf } = (await engine.build(files, "paper/main.tex", { now: NOW }))!;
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

test("a file is found when its name is written in another case, and a better one takes its place", { skip: missing }, async () => {
  const engine = load()();
  const encode = (text: string) => new TextEncoder().encode(text);
  const lines = Array.from({ length: 60 }, (_, index) => `Paragraph ${index}.\n`).join("\n");
  const files: Record<string, Uint8Array> = {
    "main.tex": encode(`\\documentclass{article}\n\\begin{document}\n\\input{Parts/One}\n${lines}\n\\end{document}`),
    "Parts/one.tex": encode("Lower case.")
  };
  const find = (build: TexBuild) => (
    /\(\.\/Parts\/([Oo]ne\.tex)/.exec(build.log)?.[1]
  );
  const first = (await engine.build(files, "main.tex", { now: NOW }))!;
  assert.deepEqual([first.messages, find(first)], [[], "one.tex"]);
  assert.equal((await engine.build({ ...files }, "main.tex", { now: NOW }))!.runs[0].line !== null, true);
  const second = (await engine.build({ ...files, "Parts/One.tex": encode("Upper case.") }, "main.tex", { now: NOW }))!;
  assert.deepEqual([second.messages, find(second)], [[], "One.tex"]);
});

test("BibLaTeX gets its bibliography from Biber", { skip: missing }, async () => {
  const create = load();
  const encode = (text: string) => new TextEncoder().encode(text);
  const files = (body: string, year: number, more = "") => ({
    "main.tex": encode([
      "\\documentclass{article}", "\\usepackage[T1]{fontenc}",
      "\\usepackage[backend=biber,style=authoryear]{biblatex}", "\\addbibresource{refs.bib}",
      "\\begin{document}", body, "\\printbibliography", "\\end{document}"
    ].join("\n")),
    "refs.bib": encode([
      `@book{knuth, author = {Donald E. Knuth}, title = {The {\\TeX}book}, publisher = {Addison-Wesley}, year = ${year}}`,
      `@article{lamport, author = {Leslie Lamport and Éva Müller}, title = {On “Time”}, journal = {J. ACM}, date = {1978-07}}${more}`
    ].join("\n"))
  });
  const engine = create();
  const build = async (project: ReturnType<typeof files>) => {
    const built = (await engine.build(project, "main.tex", { now: NOW }))!;
    const clean = (await create().build(project, "main.tex", { now: NOW }))!;
    assert.equal(stable(built.pdf) === stable(clean.pdf), true);
    return { ...built, text: (await pageTexts(built.pdf!)).join(" ") };
  };
  const first = await build(files("See \\textcite{knuth}.", 1984));
  assert.deepEqual(first.messages, []);
  assert.match(first.text, /See Knuth \(1984\)\..*Knuth, Donald E\. \(1984\)\. The TEXbook\. Addison-Wesley\./);
  // Another citation, and then another database.
  const second = await build(files("See \\textcite{knuth} and \\textcite{lamport}.", 1984));
  assert.match(second.text, /and Lamport and Müller \(1978\)\..*Lamport, Leslie and Éva Müller \(July 1978\)/);
  const third = await build(files("See \\textcite{knuth} and \\textcite{lamport}.", 1986));
  assert.match(third.text, /See Knuth \(1986\)/);
  const { messages } = await build(files("See \\textcite{knuth}.", 1986, "\n@book{broken, title = {No end}"));
  assert.deepEqual(messages.filter(({ severity }) => severity === "error"), [{
    severity: "error",
    text: 'Biber: syntax error: at end of input, expected end of entry ("}" or ")") (skipping to next "@")',
    file: "refs.bib",
    line: 3
  }]);
});

for (const program of ALL) {
  test(`a document can hold its bibliography with ${program}`, { skip: missing }, async () => {
    const create = load();
    const engine = create();
    for (const [size, year] of [["10pt", 1984], ["11pt", 1984], ["11pt", 1986]] as const) {
      const files = { "main.tex": new TextEncoder().encode([
        "\\begin{filecontents*}{refs.bib}",
        ...Array.from({ length: 200 }, (_, index) => `@book{other${index}, title = {Number ${index}}}`),
        `@book{knuth, author = {Donald E. Knuth}, title = {The Book}, publisher = {Someone}, year = ${year}}`,
        "\\end{filecontents*}", `\\documentclass[${size}]{article}`, "\\begin{document}", "See \\cite{knuth}.",
        "\\bibliographystyle{plain}", "\\bibliography{refs}", "\\end{document}", ""
      ].join("\n")) };
      const { pdf, messages } = (await engine.build(files, "main.tex", { program, now: NOW }))!;
      assert.deepEqual(messages, []);
      assert.match((await pageTexts(pdf!)).join(" "), new RegExp(`See \\[1\\]\\..*Knuth\\. The Book\\. Someone, ${year}\\.`));
      assert.equal(stable(pdf) === stable((await create().build(files, "main.tex", { program, now: NOW }))!.pdf), true);
    }
  });
}

test("Biber reads databases in the older encodings of East Asia", { skip: missing }, async () => {
  const engine = load()();
  for (const [encoding, bytes, name] of [
    ["euckr", [0xb1, 0xe8, 0xc3, 0xb6, 0xbc, 0xf6], "김철수"], ["sjis", [0x8e, 0x52, 0x93, 0x63], "山田"],
    ["gbk", [0xcd, 0xf5, 0xd0, 0xa1], "王小"], ["big5", [0xa4, 0xfd, 0xa4, 0x6a], "王大"]
  ] as [string, number[], string][]) {
    const [start, end] = ["@book{one, author = {", "}, title = {A Title}, year = 2001}\n"]
      .map((text) => [...new TextEncoder().encode(text)]);
    const built = (await engine.build({
      "main.tex": new TextEncoder().encode([
        "\\documentclass{article}", "\\usepackage{fontspec}", "\\setmainfont{UnBatang.ttf}",
        `\\usepackage[bibencoding=${encoding}]{biblatex}`, "\\addbibresource{refs.bib}",
        "\\begin{document}", "\\nocite{*}", "\\printbibliography", "\\end{document}", ""
      ].join("\n")),
      "refs.bib": new Uint8Array([...start, ...bytes, ...end])
    }, "main.tex", { now: NOW, program: "xelatex" }))!;
    assert.deepEqual(built.messages.filter(({ severity }) => severity === "error"), []);
    const text = (await pageTexts(built.pdf!)).join("");
    assert.ok(text.includes(name), `${encoding}: ${text}`);
  }
});

for (const program of ALL) {
  test(`words are divided as in their language with ${program}`, { skip: missing }, async () => {
    const words = {
      english: "hy-phen-ation", ngerman: "Sil-ben-tren-nungs-al-go-rith-mus", french: "consti-tu-tion-nel-le-ment",
      spanish: "in-de-pen-dien-te-men-te", polish: "nie-pod-le-glego", czech: "nej-ne-ob-hos-po-da-ro-va-tel-nej-simu"
    };
    const { log, messages } = (await load()().build({
      "main.tex": new TextEncoder().encode([
        "\\documentclass{article}", `\\usepackage[${Object.keys(words).join(",")}]{babel}`, "\\begin{document}",
        ...Object.entries(words).map(([language, word]) => (
          `\\selectlanguage{${language}}\\showhyphens{${word.replaceAll("-", "")}}`
        )), "x", "\\end{document}", ""
      ].join("\n"))
    }, "main.tex", { now: NOW, program }))!;
    assert.deepEqual(messages.filter(({ severity }) => severity === "error"), []);
    for (const word of Object.values(words)) {
      assert.ok(log.includes(` ${word}\n`), word);
    }
  });
}

test("a missing package is reported", { skip: missing }, async () => {
  const { pdf, messages } = (await load()().build({
    "main.tex": new TextEncoder().encode("\\documentclass{article}\n\\usepackage{nosuchpackage}\n\\begin{document}x\\end{document}")
  }, "main.tex", { now: NOW }))!;
  assert.equal(pdf, null);
  assert.match(messages[0].text, /File `nosuchpackage\.sty' not found/);
});

test("finished pages are shown before the end of a long build", { skip: missing }, async () => {
  const create = load();
  const engine = create();
  const files = slowPaper(12, 600_000);
  const build = async (project: typeof files, outdated?: () => Promise<boolean>) => {
    const drafts: TexDraft[] = [];
    const result = await engine.build(project, "main.tex", { now: NOW, onDraft: (draft) => drafts.push(draft), outdated });
    return { drafts, result };
  };
  const cold = await build(files);
  const finished = await pageTexts(cold.result!.pdf!);
  assert.equal(finished.length, 12);
  assert.ok(cold.drafts.length >= 2);
  assert.ok(cold.drafts.some(({ complete }) => complete), "the pages of the first run are shown during the second one");
  for (const { pdf, pages, complete } of cold.drafts) {
    const texts = await pageTexts(pdf);
    assert.equal(texts.length, complete ? 12 : pages);
    texts.forEach((text, page) => assert.equal(text.replace("??", "12"), finished[page]));
  }

  const edited = change(files, "main.tex", "Text 3 of", "Text 3, which is new, of");
  const next = await build(edited);
  const [first] = next.drafts;
  assert.ok(first.pages >= 4 && first.pages < 12, `the first draft has ${first.pages} pages`);
  assert.match((await pageTexts(first.pdf))[3], /Text 3, which is new, of/);
  assert.ok(new SyncTex(new TextDecoder().decode(first.synctex!)).place("/work/main.tex", 19));
  assert.equal(next.result!.runs.length, 1);
  assert.equal(stable(next.result!.pdf) === stable((await create().build(edited, "main.tex", { now: NOW }))!.pdf), true);
});

/** Pages with a picture that was made before, and not typeset with its page. */
async function pagesWithForms(pdf: Uint8Array) {
  const task = getDocument({ data: pdf.slice(), verbosity: 0 });
  const document = await task.promise;
  const pages = [];
  for (let number = 1; number <= document.numPages; number += 1) {
    const { fnArray } = await (await document.getPage(number)).getOperatorList();
    if (fnArray.includes(OPS.paintFormXObjectBegin)) {
      pages.push(number);
    }
  }
  await task.destroy();
  return pages;
}

for (const program of KEEPING) {
  test(`pages behind slow pictures are shown with those of an earlier build with ${program}`, { skip: missing }, async () => {
    const create = load();
    const engine = create();
    const picture = (colour: string) => [
      "\\begin{figure}", "\\begin{tikzpicture}", "\\foreach \\i in {1,...,1500} {",
      `\\draw[${colour}] (0,0) -- (\\i pt/30,1);`, "}", "\\end{tikzpicture}", "\\caption{Many lines}", "\\end{figure}", "\\clearpage"
    ];
    let files: Record<string, Uint8Array> = { "main.tex": new TextEncoder().encode([
      "\\documentclass{article}", "\\usepackage{tikz}", "\\begin{document}", "First page.", "\\clearpage",
      ...picture("red"), "Third page.", "\\clearpage", ...picture("blue"), "Last page.", "\\end{document}", ""
    ].join("\n")) };
    const build = async () => {
      const drafts: TexDraft[] = [];
      const { pdf } = (await engine.build(files, "main.tex", { program, now: NOW, onDraft: (draft) => drafts.push(draft) }))!;
      return { pdf: pdf!, whole: drafts.filter(({ complete }) => complete) };
    };
    await build();
    // Whoever writes on stops it, but does not have to wait for the first picture again.
    let asked = 0;
    await engine.record(async () => (asked += 1) > 1);
    assert.equal(asked, 2);
    await engine.record(async () => false);

    files = change(files, "main.tex", "First page", "Page one");
    const { pdf, whole } = await build();
    assert.equal(whole.length, 1);
    assert.deepEqual(await pagesWithForms(whole[0].pdf), [2, 4]);
    assert.deepEqual(await pageTexts(whole[0].pdf), await pageTexts(pdf));
    // The document itself is typeset without them.
    assert.deepEqual(await pagesWithForms(pdf), []);
    assert.equal(stable(pdf) === stable((await create().build(files, "main.tex", { program, now: NOW }))!.pdf), true);

    files = change(files, "main.tex", "\\usepackage{tikz}", "\\usepackage{tikz}\\tikzset{every path/.style={thick}}");
    assert.equal((await build()).whole.length, 0);
  });
}

test("a build stops for a newer one, but only after it showed something or if the last one did", { skip: missing }, async () => {
  const create = load();
  const engine = create();
  let files: Record<string, Uint8Array> = slowPaper(8, 1_000_000);
  await engine.build(files, "main.tex", { now: NOW });
  const outdated = async () => true;
  const shown: string[] = [];
  for (const words of ["One", "One two", "One two three", "One two three four"]) {
    files = change(files, "main.tex", /Text 1.*of/.exec(new TextDecoder().decode(files["main.tex"]))![0], `Text 1. ${words} of`);
    const drafts: TexDraft[] = [];
    const result = await engine.build(files, "main.tex", { now: NOW, onDraft: (draft) => drafts.push(draft), outdated });
    assert.ok(result === null, "the build stopped");
    shown.push(...await Promise.all(drafts.map(async ({ pdf }) => /Text 1\. (.*) of/.exec((await pageTexts(pdf))[1])![1])));
  }
  assert.ok(shown.length >= 2, `shown: ${shown.join(", ")}`);
  const last = (await engine.build(files, "main.tex", { now: NOW }))!;
  assert.ok(last.runs[0].line !== null);
  assert.equal(stable(last.pdf) === stable((await create().build(files, "main.tex", { now: NOW }))!.pdf), true);
});

for (const program of KEEPING) {
  test(`a picture with transparency is compressed once with ${program}`, { skip: missing }, async () => {
    const [width, height] = [600, 450];
    const picture = (seed: number) => {
      const rows = Buffer.alloc((width * 4 + 1) * height);
      for (let index = 0, value = seed; index < rows.length; index += 1) {
        value = (value * 1103515245 + 12345) & 0x7fffffff;
        rows[index] = index % (width * 4 + 1) ? value >> 20 : 0;
      }
      const chunk = (type: string, data: Buffer) => {
        const body = Buffer.concat([Buffer.from(type), data]);
        const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
        length.writeUInt32BE(data.length);
        sum.writeUInt32BE(crc32(body));
        return Buffer.concat([length, body, sum]);
      };
      const header = Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 8, 6, 0, 0, 0]);
      header.writeUInt32BE(width, 0);
      header.writeUInt32BE(height, 4);
      return new Uint8Array(Buffer.concat([
        Buffer.from("\x89PNG\r\n\x1a\n", "latin1"), chunk("IHDR", header), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))
      ]));
    };
    const create = load();
    const engine = create();
    let files: Record<string, Uint8Array> = {
      "main.tex": new TextEncoder().encode([
        "\\documentclass{article}", "\\usepackage{graphicx}", "\\begin{document}", "Some text.\n",
        "\\includegraphics[width=4cm]{a}\\includegraphics[width=5cm]{b}", "\\end{document}"
      ].join("\n")),
      "a.png": picture(1),
      "b.png": picture(2)
    };
    const kept = () => engine["images"]["files"].size;
    const check = async () => {
      const pdf = stable((await engine.build(files, "main.tex", { program, now: NOW }))!.pdf);
      assert.equal(pdf === stable((await create().build(files, "main.tex", { program, now: NOW }))!.pdf), true);
      return kept();
    };
    const first = await check();
    assert.ok(first >= 4, `${first} files are kept`);
    files = change(files, "main.tex", "Some text", "Some other text");
    assert.equal(await check(), first);
    files = { ...files, "b.png": picture(3) };
    assert.ok(await check() > first);
  });
}
