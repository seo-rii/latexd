import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { deflateRawSync, gzipSync } from "node:zlib";

import { unpack, zip } from "../src/lib/tex/archive.ts";
import { TexClient, type TexWorker } from "../src/lib/tex/client.ts";
import { Drafts, editsOf } from "../src/lib/tex/drafts.ts";
import { bibliographyMessages, messagesOf } from "../src/lib/tex/engine.ts";
import { onItsOwnPage, usesGhostscript } from "../src/lib/tex/figures.ts";
import { ImageStore } from "../src/lib/tex/images.ts";
import { inflate, PackedLibrary, type TexIndex } from "../src/lib/tex/library.ts";
import { pagesOf, restorePages } from "../src/lib/tex/memory.ts";
import { changesPictures, firstPlace, placeOf } from "../src/lib/tex/pictures.ts";
import { discover, folderOf, programOf, usesBiber } from "../src/lib/tex/programs.ts";
import { decode, encode, entriesOf, isEditable, isIgnored } from "../src/lib/tex/project.ts";
import type { TexRequest, TexResponse, TexResult } from "../src/lib/tex/protocol.ts";
import { SyncTex } from "../src/lib/tex/synctex.ts";

const bytes = (text: string) => new TextEncoder().encode(text);
const text = (value: Uint8Array) => new TextDecoder().decode(value);

test("a build shows that a document needs another program", () => {
  const files = {
    "main.tex": bytes("\\documentclass{house}\n\\begin{document}x\\end{document}"),
    "house.cls": bytes("\\LoadClass{article}\\RequirePackage{fontspec}")
  };
  const log = "fontspec.sty:45: Fatal Package\n fontspec Error: The fontspec package requires either XeTeX or\n(fontspec) LuaTeX.";
  const found = discover(files, "main.tex", log, "pdflatex")!;
  assert.equal(found.program, "xelatex");
  assert.equal(programOf(files, "main.tex"), "pdflatex");
  assert.equal(programOf(files, "main.tex", found), "xelatex");
  const edited = { ...files, "main.tex": bytes("\\documentclass{house}\n\\begin{document}y\\end{document}") };
  assert.equal(programOf(edited, "main.tex", found), "xelatex");
  assert.equal(programOf({ ...files, "house.cls": bytes("\\LoadClass{article}") }, "main.tex", found), "pdflatex");

  const needed = (said: string, program: Parameters<typeof discover>[3] = "pdflatex") =>
    discover(files, "main.tex", said, program)?.program;
  assert.equal(needed("Package hyp\nerref Error: Wrong DVI mode driver option `dvips',"), "latex");
  assert.equal(needed("LaTeX Error: Unknown graphics extension: .EPS."), "latex");
  assert.equal(needed("luacode Error: LuaTeX is required for this package.", "xelatex"), "lualatex");
  assert.equal(needed("Undefined control sequence."), undefined);
  // The project says what it wants.
  const told = { ...files, "main.tex": bytes("% !TeX program = pdflatex\n\\documentclass{house}") };
  assert.equal(discover(told, "main.tex", log, "pdflatex"), null);
});

test("the main file is the document that is most likely meant", () => {
  const document = "\\documentclass{article}\n\\begin{document}x\\end{document}";
  assert.deepEqual(entriesOf({
    "sections/intro.tex": bytes("\\section{Intro}"),
    "supplement.tex": bytes(`${document} and much more text than the paper itself`),
    "old/main.tex": bytes(document),
    "paper.tex": bytes(document),
    "commented.tex": bytes(`%${document}`),
    "references.bib": bytes(document)
  }), ["paper.tex", "supplement.tex", "old/main.tex"]);
  assert.deepEqual(entriesOf({ "a.tex": bytes("\\section{Intro}") }), []);
});

test("a document is typeset by the program that it asks for", () => {
  const program = (preamble: string, more: Record<string, Uint8Array> = {}) => (
    programOf({ "main.tex": bytes(`${preamble}\n\\begin{document}x\\end{document}`), ...more }, "main.tex")
  );
  const packages = (names: string) => `\\documentclass{article}\n\\usepackage[a=b]{${names}}`;
  assert.equal(program(packages("amsmath, graphicx")), "pdflatex");
  assert.equal(program(packages("amsmath, fontspec")), "xelatex");
  assert.equal(program(packages("luacode,fontspec")), "lualatex");
  assert.equal(program(packages("luatodonotes")), "lualatex");
  assert.equal(program(packages("piton")), "lualatex");
  assert.equal(program(packages("luatex85")), "pdflatex");
  assert.equal(program("\\documentclass{ltjsarticle}"), "lualatex");
  assert.equal(program("\\newcommand\\now{\\directlua{tex.print(os.date())}}"), "lualatex");
  assert.equal(program(`%${packages("fontspec").replace("\n", "\n%")}`), "pdflatex");
  assert.equal(program(`\\usepackage{iftex}\\ifPDFTeX\\else${packages("fontspec")}\\fi`), "pdflatex");
  assert.equal(program(`% !TeX program = lualatex\n${packages("fontspec")}`), "lualatex");
  assert.equal(program(`% !TEX TS-program = xelatex\n${packages("amsmath")}`), "xelatex");
  assert.equal(program(packages("fontspec"), { "00README.json": bytes('{"process":{"compiler":"lualatex"}}') }), "lualatex");
  assert.equal(program(packages("fontspec"), { "00README.json": bytes("not JSON") }), "xelatex");
  assert.equal(program(packages("pstricks, pst-node")), "latex");
  assert.equal(program(packages("pst-node, auto-pst-pdf")), "pdflatex");
  assert.equal(program("\\usepackage[%\n  a4paper,\n  dvips\n]{graphicx}"), "latex");
  assert.equal(program("\\usepackage[dvips]{geometry}"), "pdflatex");
  assert.equal(program("\\documentclass[dvips]{article}"), "latex");
});

test("the engine works in the folder of the document, or in the root if arXiv names the document", () => {
  const folder = (manifest: string, entry = "latex/main.tex") => folderOf({ "00README.json": bytes(manifest) }, entry);
  assert.deepEqual(folderOf({}, "latex/main.tex"), ["latex"]);
  assert.deepEqual(folder("not JSON"), ["latex"]);
  assert.deepEqual(folder('{"sources":[{"usage":"toplevel","filename":"latex/main.tex"}]}'), []);
  assert.deepEqual(folder('{"sources":[{"usage":"ignore","filename":"latex/main.tex"}]}'), ["latex"]);
  assert.deepEqual(folder('{"sources":[{"usage":"toplevel","filename":"other.tex"}]}', "a/b/main.tex"), ["a", "b"]);
  const document = bytes("\\documentclass{article}\n\\begin{document}x\\end{document}");
  assert.deepEqual(entriesOf({
    "00README.json": bytes('{"sources":[{"usage":"toplevel","filename":"latex/other.tex"}]}'),
    "main.tex": document, "latex/other.tex": document
  }), ["latex/other.tex", "main.tex"]);
});

test("an edit keeps the encoding of a file", () => {
  const latin1 = Uint8Array.from([0x63, 0x61, 0x66, 0xe9]);
  const old = decode(latin1);
  assert.deepEqual(old, { text: "café", latin1: true });
  assert.deepEqual(encode(old.text, old.latin1), latin1);
  assert.equal(decode(encode("café – 한글", true)).text, "café – 한글");
  assert.equal(decode(bytes("한글")).text, "한글");
});

test("only text of the document can be edited", () => {
  assert.ok(isEditable("sections/Intro.TEX"));
  assert.ok(isEditable("references.bib"));
  assert.ok(!isEditable("figures/plot.pdf"));
  assert.ok(isIgnored(".git/config"));
  assert.ok(isIgnored("paper/.DS_Store"));
  assert.ok(!isIgnored("figures/plot.v2.pdf"));
});

test("errors name a place in the document, and errors in packages do not", () => {
  const log = [
    "LaTeX Warning: Citation `a' on page 1 undefined on input line 12.",
    "./main.tex:7: Undefined control sequence.",
    "l.7 \\foo",
    "/texmf/tex/latex/base/size10.clo:4: Missing number, treated as zero.",
    "Package hyperref Warning: Token not allowed in a PDF string",
    "(hyperref)                (Unicode).",
    "! Emergency stop.",
    "!pdfTeX error: pdftex (file bbm10): Font bbm10 at 600 not found"
  ].join("\n");
  assert.deepEqual(messagesOf(log, (path) => (path === "./main.tex" ? "main.tex" : null)), [
    { severity: "warning", text: "Citation `a' on page 1 undefined on input line 12.", file: null, line: 12 },
    { severity: "error", text: "Undefined control sequence.", file: "main.tex", line: 7 },
    { severity: "error", text: "Missing number, treated as zero.", file: null, line: null },
    { severity: "warning", text: "Token not allowed in a PDF string (Unicode).", file: null, line: null },
    { severity: "error", text: "Emergency stop.", file: null, line: null },
    { severity: "error", text: "pdfTeX error: pdftex (file bbm10): Font bbm10 at 600 not found", file: null, line: null }
  ]);
});

test("errors of Lua say what is wrong", () => {
  const log = [
    "/texmf/ltluatex.lua:109: ", "Module luamplib Error: see above messages on input line 7", "", "stack traceback:",
    "\t[C]: in function 'error'", "\t/texmf/ltluatex.lua:109: in function </texmf/ltluatex.lua:108>",
    "Module luamplib Warning: no figures", "(luamplib)               here on input line 9",
    "{pdftex.map}][\\directlua]:1: attempt to call a nil value", "stack traceback:", "\t[\\directlua]:1: in main chunk.",
    "l.46 \\words", "         {}"
  ].join("\n");
  assert.deepEqual(messagesOf(log, () => null), [
    { severity: "error", text: "Module luamplib Error: see above messages on input line 7", file: null, line: 7 },
    { severity: "warning", text: "no figures here on input line 9", file: null, line: 9 },
    { severity: "error", text: "attempt to call a nil value", file: null, line: 46 }
  ]);
});

test("Biber is expected for BibLaTeX, unless it is told to use BibTeX", () => {
  const uses = (preamble: string, more: Record<string, Uint8Array> = { "refs.bib": bytes("") }) => (
    usesBiber({ "main.tex": bytes(preamble), ...more })
  );
  assert.equal(uses("\\usepackage{biblatex}"), true);
  assert.equal(uses("\\usepackage[backend = biber,\n  style=apa]{csquotes, biblatex}"), true);
  assert.equal(uses("\\input{preamble}", { "refs.bib": bytes(""), "my.sty": bytes("\\RequirePackage{biblatex}") }), true);
  assert.equal(uses("\\usepackage[backend=bibtex]{biblatex}"), false);
  assert.equal(uses("\\usepackage{natib} % or biblatex"), false);
  assert.equal(uses("\\usepackage{biblatex}", {}), false);
});

test("problems of a bibliography are shown where they are", () => {
  const nameOf = (path: string) => (path === "sources/refs.bib" ? "sources/refs.bib" : null);
  assert.deepEqual(bibliographyMessages("The style file: plain.bst\nWarning--empty year in knuth", nameOf), [
    { severity: "warning", text: "BibTeX: empty year in knuth", file: null, line: null }
  ]);
  assert.deepEqual(bibliographyMessages([
    "INFO - Reading 'main.bcf'",
    "WARN - I didn't find a database entry for 'nobody' (section 0)",
    "INFO - Found BibTeX data source 'sources/refs.bib'",
    "ERROR - BibTeX subsystem: /work/biber_tmp_x/1a2b_42.utf8, line 12, syntax error: found \"(\", expected \",\"",
    "INFO - ERRORS: 1"
  ].join("\n"), nameOf), [
    { severity: "warning", text: "Biber: I didn't find a database entry for 'nobody' (section 0)", file: null, line: null },
    { severity: "error", text: "Biber: syntax error: found \"(\", expected \",\"", file: "sources/refs.bib", line: 12 }
  ]);
});

test("packs are fetched when a file of them is read", () => {
  const fetched: string[] = [];
  const library = new PackedLibrary({
    packs: [
      { name: "core.pack", size: 3, directories: [["/texmf/tex/latex/base", ["article.cls", 3]]] },
      { name: "more.pack", size: 5, directories: [["/texmf/tex/latex/x", ["x.sty", 2, "y.sty", 3]]] }
    ]
  }, (name) => {
    fetched.push(name);
    return new Uint8Array(deflateRawSync("abcde"));
  });
  library.add(0, bytes("xyz"));
  assert.equal(text(library.read("/texmf/tex/latex/base/article.cls")), "xyz");
  assert.equal(library.size("/texmf/tex/latex/x/y.sty"), 3);
  assert.equal(library.size("/texmf/tex/latex/x/z.sty"), null);
  assert.ok(library.isDirectory("/texmf/tex"));
  assert.ok(!library.isDirectory("/texmf/tex/latex/base/article.cls"));
  assert.deepEqual(fetched, []);
  assert.equal(text(library.read("/texmf/tex/latex/x/y.sty")), "cde");
  assert.equal(text(library.read("/texmf/tex/latex/x/x.sty")), "ab");
  assert.deepEqual(fetched, ["more.pack"]);
  assert.equal(text(library.read("/names/y.sty")), "/texmf/tex/latex/x/\n");
  assert.equal(library.size("/names/z.sty"), null);
});

test("lines of the font map are found by both names of a font", () => {
  const lines = [
    "cmr10 CMR10 <cmr10.pfb", "round-t1 Round \" T1Encoding ReEncodeFont \" <t1.enc <round.pfb", "plain <plain.pfb",
    "round-ot1 Round <round.pfb"
  ];
  const map = `% fonts\n${lines.join("\n")}\n`;
  const library = new PackedLibrary({
    modules: {}, environment: {}, cores: {} as TexIndex["cores"],
    packs: [{ name: "map.pack", size: 1, directories: [["/texmf-var/fonts/map", ["pdftex.map", map.length]]] }]
  }, () => new Uint8Array(deflateRawSync(map)));
  const answer = (name: string) => text(library.read(`/map/${name}`));
  assert.equal(answer("cmr10"), `${lines[0]}\n`);
  assert.equal(answer("CMR10"), `${lines[0]}\n`);
  assert.equal(answer("plain"), `${lines[2]}\n`);
  for (const name of ["Round", "round-t1", "round-ot1"]) {
    assert.equal(answer(name), `${lines[1]}\n${lines[3]}\n`);
  }
  assert.equal(library.size("/map/other"), null);
  assert.ok(!text(library.read("/texmf-var/fonts/map/pdftex.map")).includes("CMR10"));
});

test("places on pages and lines of the source are found in both directions", () => {
  // One PDF point is 65781.76 of the units in the file.
  const at = (points: number) => Math.round(points * 65781.76);
  const line = (row: number, y: number) => [
    `(1,${row}:${at(100)},${at(y)}:${at(300)},${at(8)},${at(2)}`,
    `(1,${row}:${at(102)},${at(y)}:${at(4)},${at(4)},0`, `x1,${row}:${at(103)},${at(y)}`, ")",
    `x1,${row}:${at(110)},${at(y)}`,
    `g1,${row + 1}:${at(300)},${at(y)}`,
    ")"
  ];
  const synctex = new SyncTex([
    "SyncTeX Version:1", "Input:1:/work/./main.tex", "Content:",
    "{1", `[1,30:0,0:${at(600)},${at(800)},0`, ...line(10, 200), ...line(12, 212), "]", "}1",
    "{2", ...line(20, 100), "}2"
  ].join("\n"));
  assert.deepEqual(synctex.source({ page: 1, x: 112, y: 197 }), { file: "/work/main.tex", line: 10 });
  assert.deepEqual(synctex.source({ page: 1, x: 290, y: 211 }), { file: "/work/main.tex", line: 13 });
  assert.deepEqual(synctex.source({ page: 2, x: 112, y: 400 }), { file: "/work/main.tex", line: 20 });
  assert.equal(synctex.source({ page: 3, x: 0, y: 0 }), null);
  const place = synctex.place("/work/main.tex", 14)!;
  assert.deepEqual(
    [place.page, Math.round(place.x), Math.round(place.y), Math.round(place.height)],
    [2, 100, 92, 10]
  );
  assert.equal(synctex.place("/work/main.tex", 40), null);
  assert.equal(synctex.place("/work/other.tex", 10), null);
});

class FakeWorker implements TexWorker {
  static all: FakeWorker[] = [];
  onmessage: TexWorker["onmessage"] = null;
  onerror: TexWorker["onerror"] = null;
  sent: TexRequest[] = [];
  terminated = false;

  constructor() {
    FakeWorker.all.push(this);
  }

  postMessage(message: TexRequest) {
    this.sent.push(message);
    if (message.type === "open") {
      queueMicrotask(() => this.reply({ type: "ready" }));
    }
  }

  terminate() {
    this.terminated = true;
  }

  reply(data: TexResponse) {
    this.onmessage?.({ data } as MessageEvent<TexResponse>);
  }

  builds() {
    return this.sent.filter((message) => message.type === "build");
  }

  finish(log: string) {
    const result: TexResult = { pdf: null, log, messages: [], runs: [], milliseconds: 1 };
    this.reply({ type: "built", id: this.builds().at(-1)!.id, result });
  }
}

const turn = () => new Promise((resolve) => setImmediate(resolve));

test("a newer project is sent at once, and only with the files that changed", async () => {
  FakeWorker.all = [];
  const client = new TexClient(() => new FakeWorker(), "/tex");
  const picture = bytes("picture");
  const drafts: string[] = [];
  const first = client.build({ "main.tex": bytes("1"), "a.png": picture }, "main.tex", "xelatex", 1, ({ pdf }) => drafts.push(text(pdf)));
  await turn();
  const second = client.build({ "main.tex": bytes("2"), "a.png": picture }, "main.tex", "pdflatex");
  await turn();
  const [worker] = FakeWorker.all;
  assert.deepEqual(worker.builds().map(({ names, files }) => [names, Object.keys(files)]), [
    [["main.tex", "a.png"], ["main.tex", "a.png"]],
    [["main.tex", "a.png"], ["main.tex"]]
  ]);
  assert.deepEqual(worker.builds().map(({ program }) => program), ["xelatex", "pdflatex"]);
  worker.reply({ type: "draft", id: worker.builds()[0].id, draft: { pdf: bytes("page 1"), complete: false } });
  worker.reply({ type: "outdated", id: worker.builds()[0].id });
  assert.equal(await first, null);
  assert.deepEqual(drafts, ["page 1"]);
  worker.finish("second");
  assert.equal((await second)?.log, "second");
  assert.equal(FakeWorker.all.length, 1);
  client.destroy();
  assert.ok(worker.terminated);
});

test("while the engine loads, only the newest project waits for it", async () => {
  FakeWorker.all = [];
  const client = new TexClient(() => new FakeWorker(), "/tex");
  const first = client.build({ "main.tex": bytes("1") }, "main.tex", "pdflatex");
  const second = client.build({ "main.tex": bytes("2") }, "main.tex", "pdflatex");
  assert.equal(await first, null);
  await turn();
  const [worker] = FakeWorker.all;
  assert.deepEqual(worker.builds().map(({ files }) => text(files["main.tex"])), ["2"]);
  worker.finish("second");
  assert.equal((await second)?.log, "second");
  client.destroy();
});

test("a build may take long as long as pages arrive", async () => {
  FakeWorker.all = [];
  const client = new TexClient(() => new FakeWorker(), "/tex", 60);
  const build = client.build({}, "main.tex", "pdflatex");
  await turn();
  const [worker] = FakeWorker.all;
  for (let page = 0; page < 4; page += 1) {
    await new Promise((resolve) => setTimeout(resolve, 30));
    worker.reply({ type: "draft", id: worker.builds()[0].id, draft: { pdf: bytes("page"), complete: false } });
  }
  worker.finish("done");
  assert.equal((await build)?.log, "done");
  client.destroy();
});

test("a build that does not end is given up, and the next one gets a new engine", async () => {
  FakeWorker.all = [];
  const client = new TexClient(() => new FakeWorker(), "/tex", 20);
  await assert.rejects(client.build({}, "main.tex", "pdflatex"), /did not finish/);
  assert.ok(FakeWorker.all[0].terminated);
  const next = client.build({ "main.tex": bytes("text") }, "main.tex", "pdflatex");
  await turn();
  assert.deepEqual(Object.keys(FakeWorker.all[1].builds()[0].files), ["main.tex"]);
  FakeWorker.all[1].finish("again");
  assert.equal((await next)?.log, "again");
  client.destroy();
});

test("an engine that breaks does not leave questions open", async () => {
  FakeWorker.all = [];
  const client = new TexClient(() => new FakeWorker(), "/tex");
  assert.equal(await client.source(1, 2, 3), null);
  const build = client.build({}, "main.tex", "pdflatex");
  await turn();
  const question = client.place({ file: "main.tex", line: 3 });
  FakeWorker.all[0].onerror?.({ message: "out of memory", preventDefault() {} } as ErrorEvent);
  await assert.rejects(build, /out of memory/);
  assert.equal(await question, null);
  client.destroy();
  await assert.rejects(client.build({}, "main.tex", "pdflatex"), /closed/);
});

test("the first draft shows the last change, and later ones follow at least every second", () => {
  const lines = (count: number) => bytes(Array.from({ length: count }, (_, line) => `line ${line}\n`).join(""));
  const [before, after] = [lines(100), lines(100)];
  after.set(bytes("LINE"), 200);
  const old = new Map([["/work/main.tex", before], ["/work/a.png", bytes("1")], ["/work/unread.tex", bytes("1")]]);
  const now = new Map([["/work/main.tex", after], ["/work/a.png", bytes("2")], ["/work/unread.tex", bytes("2")]]);
  const edits = editsOf(old, now, new Set(["/work/main.tex", "/work/a.png"]));
  assert.deepEqual(edits, [{ path: "/work/main.tex", end: 204 }, { path: "/work/a.png", end: 0 }]);

  const reads = new Map([["/work/main.tex", { until: 150 }], ["/work/a.png", { until: 1 }]]);
  const drafts = new Drafts(edits, 0, 100, 2, 60_000);
  assert.equal(drafts.wants({ pages: 4, reads }, 200), false);
  reads.set("/work/main.tex", { until: 230 });
  assert.equal(drafts.wants({ pages: 4, reads }, 210), false);
  assert.equal(drafts.wants({ pages: 5, reads }, 220), true);
  drafts.shown(5, 220, 10);
  assert.equal(drafts.wants({ pages: 6, reads }, 330), false);
  assert.equal(drafts.wants({ pages: 6, reads }, 340), true);
  drafts.shown(6, 5000, 10);
  assert.equal(drafts.wants({ pages: 7, reads }, 5900), false);
  assert.equal(drafts.wants({ pages: 6, reads }, 7000), false);
  assert.equal(drafts.wants({ pages: 7, reads }, 6000), true);
  assert.equal(drafts.wants({ pages: 7, reads }, 59_700), false);
  assert.equal(drafts.wants({ pages: 7, reads }, 90_000), false);
  assert.equal(drafts.wants({ pages: 7, reads }, 90_400), true, "the document is much longer now");
});

test("compressed pictures that were not used for longest are dropped", () => {
  const images = new ImageStore(10);
  images.write("a", bytes("1234"));
  images.write("b", bytes("1234"));
  assert.equal(text(images.read("a")), "1234");
  images.write("c", bytes("1234"));
  assert.deepEqual(["a", "b", "c"].map((name) => images.size(name)), [4, null, 4]);
  images.write("a", bytes("123456"));
  assert.deepEqual(["a", "c"].map((name) => images.size(name)), [6, 4]);
});

test("packages are fetched together before the engine asks for them", async () => {
  const contents: Record<string, string> = {
    "a.cls": "\\LoadClass[10pt]{b}\n% \\RequirePackage{unused}\n\\RequirePackage{c, d}",
    "b.cls": "", "c.sty": "\\RequirePackage{own}", "d.sty": "", "own.sty": "", "unused.sty": ""
  };
  const library = new PackedLibrary({
    packs: [
      { name: "core", size: 0, directories: [] },
      ...Object.entries(contents).map(([name, content]) => (
        { name, size: content.length, directories: [["/texmf/tex", [name, content.length]]] as [string, (string | number)[]][] }
      ))
    ]
  }, () => assert.fail("fetched too late"));
  const fetched: string[] = [];
  await library.prefetch({
    "main.tex": bytes("\\documentclass{a}\n\\usepackage{missing}"), "own.sty": bytes("")
  }, async (name) => {
    fetched.push(name);
    return inflate(new Blob([new Uint8Array(deflateRawSync(contents[name]))]).stream());
  });
  assert.deepEqual(fetched, ["a.cls", "b.cls", "c.sty", "d.sty"]);
  assert.equal(text(library.read("/texmf/tex/c.sty")), "\\RequirePackage{own}");
});

test("archives of papers are read, and the source can be saved as one", async () => {
  const paper = { "main.tex": bytes("text"), "figures/그림.pdf": Uint8Array.from([0, 255, 1]), "empty.tex": bytes("") };
  assert.deepEqual(await unpack("paper.zip", zip(paper)), paper);
  assert.deepEqual(
    await unpack("paper.zip", zip(Object.fromEntries(Object.entries(paper).map(([name, value]) => [`a/b/${name}`, value])))),
    paper
  );
  await assert.rejects(unpack("paper.rar", bytes("Rar!")), /not a \.zip or \.tar\.gz/);

  const folder = mkdtempSync(path.join(tmpdir(), "latexd-archive-"));
  try {
    const long = `${"long-folder-name/".repeat(9)}text.tex`;
    const files: Record<string, Uint8Array> = { ...paper, [long]: bytes("deep") };
    for (const [name, value] of Object.entries(files)) {
      mkdirSync(path.dirname(path.join(folder, "in", name)), { recursive: true });
      writeFileSync(path.join(folder, "in", name), value);
    }
    for (const format of ["gnu", "pax"]) {
      execFileSync("tar", ["-czf", path.join(folder, "a.tar.gz"), `--format=${format}`, "-C", path.join(folder, "in"), "."]);
      const found = await unpack("a.tar.gz", new Uint8Array(readFileSync(path.join(folder, "a.tar.gz"))));
      assert.deepEqual(new Map(Object.entries(found)), new Map(Object.entries(files)), format);
    }
  } finally {
    rmSync(folder, { recursive: true });
  }
  assert.deepEqual(Object.keys(await unpack("2101.00001.gz", new Uint8Array(gzipSync("\\documentclass")))), ["2101.00001.tex"]);
});

test("the commands for pictures are read between the parts of the text", () => {
  const place = (source: string, after: string) => {
    const found = firstPlace(source, source.indexOf(after) + after.length);
    return found === null ? null : source.slice(found);
  };
  const source = "\\begin{document}\nOne\n\\begin{figure}\n\\begin{tikzpicture}\n\\draw;\n\\end{tikzpicture}\n\\end{figure}\nTwo\n";
  assert.match(place(source, "One\n")!, /^\\begin\{figure\}/);
  assert.match(place(source, "{figure}\n")!, /^\\begin\{tikzpicture\}/);
  // Not in the picture, but right after it.
  assert.equal(place(source, "\\draw;\n"), "\\end{figure}\nTwo\n");
  assert.equal(place(source, "\\end{figure}\nTwo\n"), "");
  assert.equal(place("\\newcommand\\one{% {\n  a \\{\n}\n% }\nb\n", "one{% {\n"), "% }\nb\n");
  const verbatim = "\\begin{verbatim}\n\\begin{tabular} }\n\\end{verbatim}\n\\verb|{|\nb\n";
  assert.equal(place(verbatim, "verbatim}\n"), "\\verb|{|\nb\n");
  assert.equal(place(verbatim, "|{|\n"), "b\n");
  assert.equal(place("\\begin{align*}\na\n", "a\n"), null);
});

test("a slow place is known by its picture, and some edits may change other pictures", () => {
  const picture = (colour: string) => `One\n\\begin{tikzpicture}\n\\draw[${colour}];\n\\end{tikzpicture}\n`;
  assert.match(placeOf(picture("red")), /^\\begin\{tikzpicture\}/);
  assert.notEqual(placeOf(picture("red")), placeOf(picture("blue")));
  assert.equal(placeOf(`Two\n${picture("red")}`), placeOf(picture("red")));
  assert.equal(placeOf(`${picture("red")}\\more\n`), "\\more\n");

  const changes = (before: string, after: string) => {
    const file = (line: string) => bytes(`\\tikzset{x=1}\n${line}\n\\newcommand\\a{b}\n`);
    return changesPictures("/work/main.tex", file(before), file(after));
  };
  assert.ok(changes("\\tikzset{y=1}", "\\tikzset{y=2}"));
  assert.ok(changes("\\def\\c{1}", ""));
  assert.ok(changes("a", "a\n\\definecolor{c}{gray}{1}"));
  assert.ok(!changes("a", "b \\emph{c} $\\subset \\mathcal{A}$"));
  assert.ok(!changes("\\draw (0,0);", "\\draw (0,1);\n\\newpage"));
  assert.ok(changesPictures("/work/data.csv", bytes("1"), bytes("2")));
});

test("a figure gets a page that is as large as the figure", () => {
  const moved = (source: string | Uint8Array) => (
    new TextDecoder("latin1").decode(onItsOwnPage(typeof source === "string" ? bytes(source) : source))
  );
  const page = (size: string, corner: string, end = "\n") => (
    ["%%BoundingBox: 0 0 " + size, `<< /PageSize [${size}] >> setpagedevice`, `gsave ${corner} translate`, ""].join(end)
  );
  assert.equal(
    moved("%!PS\n\n%%Title: a\n%%BoundingBox: 10 20.3 110 72.4\n%%EndComments\nshowpage\n"),
    `%!PS\n%%Title: a\n${page("100 52.1", "-10 -20.3")}%%EndComments\nshowpage\n\ngrestore\n`
  );
  const later = "%!PS\r%%BoundingBox: (atend)\r%%EndComments\rshowpage\r%%Trailer\r%%BoundingBox: 0 0 5 6\r";
  assert.equal(moved(later), `%!PS\r${page("5 6", "0 0", "\r")}${later.slice(later.indexOf("%%EndC"))}\rgrestore\r`);
  assert.equal(moved("%!PS\nshowpage\n%%BoundingBox: 0 0 5 6\n"), "%!PS\nshowpage\n%%BoundingBox: 0 0 5 6\n");
  const small = bytes("%!PS\n%%BoundingBox: 0 0 5 6\nshowpage\n");
  const withPreview = new Uint8Array(30 + small.length + 9);
  withPreview.set([0xc5, 0xd0, 0xd3, 0xc6, 30, 0, 0, 0, small.length]);
  withPreview.set(small, 30);
  assert.equal(moved(withPreview), `%!PS\n${page("5 6", "0 0")}showpage\n\ngrestore\n`);
});

test("Ghostscript is expected for figures that have no other form", () => {
  assert.equal(usesGhostscript(["main.tex", "a.eps"]), true);
  assert.equal(usesGhostscript(["main.tex", "a.eps", "a.pdf", "b.EPS", "b-eps-converted-to.pdf"]), false);
  assert.equal(usesGhostscript(["main.tex", "a.pdf"]), false);
});

test("copies of an engine's memory share the pages that are the same", () => {
  const PAGE = 65536;
  const memory = new WebAssembly.Memory({ initial: 4 });
  const write = (at: number, value: number) => { new Uint8Array(memory.buffer)[at] = value; };
  write(5, 1);
  write(2 * PAGE + 9, 2);
  const one = pagesOf(memory, []);
  assert.equal(one.length, 4);
  assert.equal(one[1], one[3], "empty pages are the same array");
  assert.deepEqual([one[0][5], one[2][9]], [1, 2]);

  write(5, 3);
  write(2 * PAGE - 1, 4);
  memory.grow(1);
  write(4 * PAGE, 5);
  const before = new Uint8Array(memory.buffer).slice();
  const two = pagesOf(memory, one);
  assert.deepEqual(new Uint8Array(memory.buffer), before, "the memory stays as it is");
  assert.deepEqual([two[0][5], two[1][PAGE - 1], two[4][0]], [3, 4, 5]);
  assert.equal(two[2], one[2]);
  assert.equal(two[3], one[3]);
  assert.deepEqual([one[0][5], one[1][PAGE - 1]], [1, 0], "the older copy stays as it is");

  const other = new WebAssembly.Memory({ initial: 2 });
  restorePages(other, two);
  assert.deepEqual(new Uint8Array(other.buffer), before);
});
