import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { makeBibliography, numericBibliography } from "../src/lib/biblatex.ts";
import { initialCompilerChoice, rememberCompilerChoice, withoutCompilerChoice } from "../src/lib/compiler-choice.ts";
import { engineRunAt, engineSourceSelection } from "../src/lib/engine-source.ts";
import { drawingSize } from "../src/lib/engine-drawing.ts";
import { TexEngineClient, type EngineAssets, type EngineTimes, type EngineWorkerHandle } from "../src/lib/tex-engine-client.ts";
import { TexEngineCrash, type TexEngineHost } from "../src/lib/tex-engine-instance.ts";
import type { EngineBuild, EngineReport, EngineRequest, EngineResponse } from "../src/lib/tex-engine-protocol.ts";
import { TexEngineWorker, type EngineWorkerServices } from "../src/lib/tex-engine-worker.ts";
import { findTexFile, parseTexFileIndex, texFileUrl, type TexFileIndex } from "../src/lib/tex-files.ts";

const bytes = (text: string) => new TextEncoder().encode(text);
const text = (data: Uint8Array) => new TextDecoder().decode(data);
const digest = (character: string) => character.repeat(32);
const module = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
const turn = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

const index: TexFileIndex = {
  version: 1, format_key: "key", format: digest("0"),
  dirs: ["tex/latex/base", "tex/latex/other/base", "fonts/tfm/cm", "fonts/pk/ljfour/public/cm"],
  files: {
    tex: { "a.sty": [0, digest("a"), 1, digest("b")] },
    tfm: { "cmr10.tfm": [2, digest("c")] },
    pk: { "cmr10.600pk": [3, digest("d")] }
  },
  prefetch: [digest("a")]
};

test("TeX files are found by kind, name and the end of the directory", () => {
  const found = (kind: string, name: string) => findTexFile(index, kind, name);
  assert.deepEqual(found("tex", "a.sty"), { path: "/texmf/tex/latex/base/a.sty", digest: digest("a") });
  assert.equal(found("image", "a.sty")?.digest, digest("a"));
  assert.equal(found("tex", "other/base/a.sty")?.digest, digest("b"));
  assert.equal(found("tfm", "a.sty"), null);
  assert.deepEqual(found("pk", "cmr10.600pk"), {
    path: "/texmf/fonts/pk/ljfour/public/cm/cmr10.600pk", digest: digest("d")
  });
  assert.equal(found("pk", "cmr10.300pk"), null);
  assert.equal(found("tex", "cmr10.600pk"), null);
  // `se` is only a part of a directory name.
  assert.equal(found("tex", "se/a.sty"), null);
  for (const name of ["", "../base/a.sty", "/a.sty", "base//a.sty", "./a.sty", "base\\a.sty", "a.sty\0",
    "constructor", "__proto__", "x".repeat(2000)]) {
    assert.equal(found("tex", name), null, name);
  }
  assert.equal(found("constructor", "name"), null);
});

test("a damaged index and unknown digests are refused", () => {
  assert.equal(parseTexFileIndex(JSON.stringify(index)).format_key, "key");
  assert.throws(() => parseTexFileIndex("<html>"), /not valid JSON/);
  assert.throws(() => parseTexFileIndex("null"), /another version/);
  assert.throws(() => parseTexFileIndex(JSON.stringify({ ...index, version: 9 })), /another version/);
  assert.throws(() => parseTexFileIndex(JSON.stringify({ ...index, format: "../x" })), /damaged/);
  const damaged = { ...index, files: { tex: { "a.sty": [0, "../../secret"] } } };
  assert.throws(() => findTexFile(damaged, "tex", "a.sty"), /damaged/);
  assert.equal(texFileUrl("/texmf", digest("a")), `/texmf/files/${digest("a")}.bin`);
  assert.throws(() => texFileUrl("/texmf", "../x"), /digest/);
});

test("the engine is used only after an explicit choice", () => {
  const values = new Map<string, string>();
  const store = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
    removeItem: (key: string) => { values.delete(key); }
  };
  const choice = (query: string) =>
    initialCompilerChoice(new URL(`https://example.test/${query}`), () => store);
  assert.equal(choice(""), "wasi");
  assert.equal(choice("?compiler=other"), "wasi");
  assert.equal(choice("?compiler=engine"), "engine");
  assert.equal(choice(""), "engine");
  assert.equal(choice("?compiler=wasi"), "wasi");
  assert.equal(choice(""), "wasi");
  rememberCompilerChoice("engine", () => store);
  assert.equal(choice(""), "engine");
  assert.equal(
    withoutCompilerChoice(new URL("https://example.test/a?compiler=engine&b=1#c")).href,
    "https://example.test/a?b=1#c"
  );
  const forbidden = () => { throw new Error("forbidden"); };
  assert.equal(initialCompilerChoice(new URL("https://example.test/?compiler=engine"), forbidden), "engine");
  assert.equal(initialCompilerChoice(new URL("https://example.test/"), forbidden), "wasi");
});

test("a point of a page leads to the text that made it", () => {
  const map = { files: ["main.tex"], runs: [
    [0, 0, 4, 10, 10, 30, 20], [0, 6, 9, 40, 10, 60, 20]
  ] as [number, number, number, number, number, number, number][] };
  assert.deepEqual([engineRunAt(map, 45, 15)?.start, engineRunAt(map, 32, 21)?.start], [6, 0]);
  assert.equal(engineRunAt(map, 100, 100), null);
  // The second character is one byte in the file and two in UTF-8.
  const latin1 = Uint8Array.of(0x61, 0xe9, 0x62, 0x0a, 0x63, 0x64);
  const selection = engineSourceSelection("main.tex", 4, 6, latin1);
  assert.deepEqual([selection?.line, selection?.column, selection?.start_index, selection?.end_index], [2, 1, 4, 6]);
  assert.equal(engineSourceSelection("missing.tex", 0, 1, undefined), null);
});

test("drawings keep the shape of the page and the limits of a bitmap", () => {
  assert.deepEqual(drawingSize(600, 800, 900), { width: 900, height: 1200 });
  const large = drawingSize(600, 800, 100_000);
  assert.ok(large.width * large.height <= 8_000_000 && large.height <= 4096);
  const strip = drawingSize(10, 10_000, 1000);
  assert.ok(strip.height <= 4096 && strip.width >= 1);
});

// --- numeric biblatex requests ---

const article = readFileSync(new URL("./fixtures/biblatex/works.bib", import.meta.url), "utf8");
const book = readFileSync(new URL("./fixtures/biblatex/books.bib", import.meta.url), "utf8");
const works = article + "\n" + book;
const source = (path: string) =>
  `<bcf:datasource type="file" datatype="bibtex" glob="false">${path}</bcf:datasource>`;
const citations = [
  '<bcf:bibdata section="0">',
  source("works.bib"),
  '</bcf:bibdata>',
  '<bcf:section number="0">',
  '<bcf:citekey order="1" intorder="1">other</bcf:citekey>',
  '<bcf:citekey order="1" intorder="2">smith</bcf:citekey>',
  '<bcf:citekey order="2" intorder="1">other</bcf:citekey>'
].join("\n");
const split = citations.replace(source("works.bib"), [source("works.bib"), source("refs/books.bib")].join("\n"));

test("a numeric data list uses citation order or distinct author names", () => {
  const project = new Map([["works.bib", bytes(works)]]);
  const list = text(numericBibliography(citations, project, { order: "none", version: "3.2" })!);
  assert.match(list, /bbl format version 3\.2/);
  assert.deepEqual(list.match(/\\entry\{[^}]+\}/g), ["\\entry{other}", "\\entry{smith}"]);
  assert.ok(list.includes("\\field{pages}{12\\bibrangedash 22}"));
  assert.ok(list.includes("\\range{pages}{11}"));
  assert.ok(list.includes("\\name{author}{2}"));
  assert.ok(list.includes("\\list{publisher}{1}{{Field}}"));
  const profile = { order: "nty", version: "3.3" } as const;
  const sorted = text(numericBibliography(citations, project, profile)!);
  assert.match(sorted, /bbl format version 3\.3/);
  assert.ok(sorted.includes("\\datalist[entry]{nty/global//global/global/global}"));
  assert.ok(sorted.includes("\\entry{smith}{article}{}{}"));
  assert.deepEqual(sorted.match(/\\entry\{[^}]+\}/g), ["\\entry{smith}", "\\entry{other}"]);
  project.set("works.bib", bytes(works.replace("Lee, Henry", "Henry Bell")));
  assert.equal(numericBibliography(citations, project, profile), null);
});

test("numeric sorting and citation order span all local databases", () => {
  const single = new Map([["works.bib", bytes(works)]]);
  const project = new Map([["works.bib", bytes(article)], ["refs/books.bib", bytes(book)]]);
  for (const version of ["3.2", "3.3"] as const) {
    for (const order of ["none", "nty"] as const) {
      const expected = numericBibliography(citations, single, { order, version });
      assert.ok(expected);
      assert.deepEqual(numericBibliography(split, project, { order, version }), expected);
    }
  }
});

const refsection = (id: number, path: string, keys: string[], resume = "") => [
  "</bcf:section>",
  `<!-- SECTION ${id} -->`,
  `<bcf:bibdata section="${id}">`,
  source(path),
  "</bcf:bibdata>",
  `<bcf:section number="${id}">`,
  ...keys.map((key, i) => `<bcf:citekey order="1" intorder="${i + 1}">${key}</bcf:citekey>`),
  "</bcf:section>",
  "<!-- SECTION 0 (cont.) -->",
  '<bcf:section number="0">',
  resume
].join("\n");
const outer = citations.slice(0, citations.indexOf("<bcf:citekey"));
const dataLists = ({ order, version }: { order: string; version: string }, ...ids: number[]) => ids.map((id) => {
  const suffix = version === "3.2" ? "" : "/global";
  const attrs = [
    `name="${order}/global//global/global${suffix}"`, 'type="entry"', `sortingtemplatename="${order}"`,
    'sortingnamekeytemplatename="global"', 'labelprefix=""', 'uniquenametemplatename="global"',
    'labelalphanametemplatename="global"'
  ];
  if (suffix) attrs.push('namehashtemplatename="global"');
  return `${id}"\n${attrs.map((a) => " ".repeat(16) + a).join("\n")}>\n  </bcf:datalist>\n`;
});

test("refsections restart numbering and ordering while the main section resumes", () => {
  const project = new Map([["works.bib", bytes(works)]]);
  const body = outer + '<bcf:citekey order="1" intorder="1">smith</bcf:citekey>'
    + refsection(1, "works.bib", ["other", "smith"], '<bcf:citekey order="2" intorder="1">other</bcf:citekey>')
    + refsection(2, "works.bib", ["smith"]);
  for (const version of ["3.2", "3.3"] as const) {
    for (const order of ["none", "nty"] as const) {
      const result = text(numericBibliography(body, project, { version, order }, dataLists({ version, order }, 1, 2, 0))!);
      assert.deepEqual(result.match(/\\(?:refsection|entry)\{[^}]+\}/g), [
        "\\refsection{0}", "\\entry{smith}", "\\entry{other}",
        "\\refsection{1}", ...(order === "none" ? ["\\entry{other}", "\\entry{smith}"] : ["\\entry{smith}", "\\entry{other}"]),
        "\\refsection{2}", "\\entry{smith}"
      ]);
      assert.equal(result.match(/\\endinput/g)?.length, 1);
    }
  }
});

test("a refcontext in a section emits its own order and the global citation list", () => {
  const project = new Map([["works.bib", bytes(works)]]);
  const body = citations + refsection(1, "works.bib", ["other", "smith"]);
  for (const version of ["3.2", "3.3"] as const) {
    for (const order of ["none", "nty"] as const) {
      const profile = { version, order, mixed: true };
      const other = order === "none" ? "nty" : "none";
      const main = dataLists(profile, 0);
      const secondary = dataLists({ version, order: other }, 1);
      const both = dataLists(profile, 1);
      const make = (lists: string[]) => numericBibliography(body, project, profile, lists);
      const data = make([...secondary, ...main]);
      assert.ok(data);
      assert.deepEqual(make([...both, ...secondary, ...main]), data);
      assert.deepEqual(make([...secondary, ...both, ...main]), data);
      const entries = (name: string) => name === "none" ? ["other", "smith"] : ["smith", "other"];
      assert.deepEqual([...text(data).matchAll(/\\entry\{([^}]+)\}/g)].map((m) => m[1]),
        [...entries(order), ...entries(other), ...entries(order)]);
      assert.deepEqual([...text(data).matchAll(/\\datalist\[entry\]\{(\w+)\//g)].map((m) => m[1]),
        [order, other, order]);
      assert.equal(numericBibliography(body, project, { order, version }, [...secondary, ...main]), null);
      for (const bad of [
        ...main, secondary[0].replace('labelprefix=""', 'labelprefix="A"'),
        secondary[0].replace(`name="${other}/`, `name="${order}/`), secondary[0].replace('1"', '01"'),
        secondary[0].replace('type="entry"', 'type="list"')
      ]) assert.equal(make([bad, ...main]), null);
      assert.equal(make([...secondary, ...secondary, ...main]), null);
    }
  }
});

test("implicit default lists count toward the output limit and require a verified sort", () => {
  const profile = { order: "nty", version: "3.3", mixed: true } as const;
  const project = new Map([["works.bib", bytes(works)]]);
  const make = (n: number) => {
    const ids = Array.from({ length: n }, (_, i) => i + 1);
    const body = outer + ids.map((id) => refsection(id, "works.bib", ["other", "smith"])).join("");
    return numericBibliography(body, project, profile, dataLists({ order: "none", version: "3.3" }, ...ids));
  };
  assert.ok(make(64));
  assert.equal(make(65), null);
  project.set("works.bib", bytes(works.replace("Lee, Henry", "Henry Bell")));
  assert.equal(make(1), null);
});

test("section-local files can reuse keys without leaking into other sections", () => {
  const project = new Map([["works.bib", bytes(article)], ["books.bib", bytes(book.replace("other", "smith"))]]);
  const profile = { order: "none", version: "3.3" } as const;
  const body = outer.replace(source("works.bib") + "\n", "")
    + (refsection(1, "works.bib", ["smith"]) + refsection(2, "books.bib", ["smith"])).replaceAll(' glob="false"', "");
  const result = text(numericBibliography(body, project, profile, dataLists(profile, 1, 2))!);
  assert.deepEqual(result.match(/\\(?:refsection|field\{title\})\{[^}]+\}/g), [
    "\\refsection{1}", "\\field{title}{On bright clouds}", "\\refsection{2}", "\\field{title}{Fresh Rain}"
  ]);
  assert.equal(numericBibliography(body, project, profile, dataLists(profile, 1)), null);
  assert.equal(numericBibliography(body, project, profile, dataLists(profile, 1, 2, 3)), null);
  project.set("books.bib", bytes(book));
  assert.equal(numericBibliography(body, project, profile), null);
});

test("invalid section transitions and section-local controls reject the entire request", () => {
  const project = new Map([["works.bib", bytes(works)]]);
  const profile = { order: "none", version: "3.2" } as const;
  const next = refsection(1, "works.bib", ["other"]);
  for (const bad of [
    next.replace('section="1"', 'section="0"'), next.replace('number="1"', 'number="2"'),
    next.replace("SECTION 1", "SECTION 2"), next.replace("SECTION 0 (cont.)", "SECTION 1 (cont.)"),
    next.replace('number="0"', 'number="1"'), next.slice(0, next.lastIndexOf("</bcf:section>")),
    next.replace('glob="false"', 'glob="true"'), next.replace("works.bib", "../works.bib"),
    next + next, next + '<bcf:citekey order="1" intorder="1">smith</bcf:citekey>'
  ]) assert.equal(numericBibliography(citations + bad, project, profile), null);
});

test("refsections share the file budget and bound repeated output", () => {
  const profile = { order: "none", version: "3.3" } as const;
  const project = new Map([["works.bib", bytes(works.padEnd(512 * 1024))], ["books.bib", bytes(book)]]);
  const make = (sections: string) => numericBibliography(outer + sections, project, profile);
  assert.ok(make(refsection(1, "works.bib", ["smith"])));
  assert.equal(make(refsection(1, "books.bib", ["other"])), null);
  const full = Array.from({ length: 128 }, (_, i) => refsection(i + 1, "works.bib", ["other", "smith"])).join("");
  assert.ok(make(full));
  assert.equal(make(full + refsection(129, "works.bib", ["other"])), null);
});

test("the byte and entry limits apply across databases, including uncited entries", () => {
  const make = (first: string, second: string) => numericBibliography(split, new Map([
    ["works.bib", bytes(first)], ["refs/books.bib", bytes(second)]
  ]), { order: "none", version: "3.2" });
  const padded = article.padEnd(512 * 1024 - book.length);
  assert.ok(make(padded, book));
  assert.equal(make(padded, book + " "), null);
  const extra = Array.from({ length: 254 }, (_, i) => article.replace("smith", "unused" + i)).join("\n");
  assert.ok(make(article + extra, book));
  assert.equal(make(article + extra, book + book.replace("other", "extra")), null);
  assert.equal(make(article + article.replace("smith", "unused"), book + book.replace("other", "unused")), null);
  assert.equal(make(article + book.slice(0, 10), book.slice(10)), null);
});

test("a second data source must be distinct, local and valid even if it is not cited", () => {
  const project = new Map([["works.bib", bytes(works)], ["refs/books.bib", bytes("")]]);
  const make = (control: string) => numericBibliography(control, project, { order: "none", version: "3.2" });
  assert.ok(make(split));
  for (const bad of [
    split.replace("refs/books.bib", "missing.bib"),
    split.replace(source("refs/books.bib"), source("refs/books.bib") + "\n" + source("refs/books.bib")),
    split.replace(source("refs/books.bib"), source("refs/books.bib").replace('type="file"', 'type="remote"')),
    split.replace(source("refs/books.bib"), source("refs/books.bib").replace('glob="false"', 'glob="true"')),
    split.replace("</bcf:bibdata>", '</bcf:bibdata>\n<bcf:bibdata section="0">\n</bcf:bibdata>'),
    citations.replace(source("works.bib") + "\n", "")
  ]) assert.equal(make(bad), null);
  for (const path of ["https://example.org/books.bib", "//remote/books.bib", "./books.bib", "refs/../books.bib"]) {
    project.set(path, bytes(""));
    assert.equal(make(split.replace("refs/books.bib", path)), null);
  }
  project.set("refs/books.bib", bytes(book));
  assert.equal(make(split), null);
  project.set("refs/books.bib", bytes("@invalid"));
  assert.equal(make(split), null);
});

test("unsupported controls, fields and resources never make a partial bibliography", async () => {
  const project = new Map([["works.bib", bytes(works)]]);
  const profile = { order: "none", version: "3.2" } as const;
  assert.equal(await makeBibliography(citations + "</bcf:section>", project), null);
  for (const bad of ["missing.bib", "../works.bib", "/works.bib", "https://example.org/works.bib"]) {
    assert.equal(numericBibliography(citations.replace("works.bib", bad), project, profile), null);
  }
  for (const bad of [
    citations.replace("smith", "absent"), citations.replace("other", "*"),
    citations.replace('section number="0"', 'section number="1"'),
    citations.replace('glob="false"', 'glob="true"')
  ]) assert.equal(numericBibliography(bad, project, profile), null);
  for (const bad of [
    works + works, works.replace("@book", "@online"), works.replace("1998", "1998, year=2000"),
    works.replace("1998", "1998, doi={unknown}"), works.replace("Light", "\\input data"),
    works.replace("Field", "{Field}"), works.replace("Ada Bell", "Ada de Bell"),
    works.replace("12--22", "22--12"), works.replace("Field", "Field and Hill"),
    works.slice(0, works.lastIndexOf("}"))
  ]) {
    project.set("works.bib", bytes(bad));
    assert.equal(numericBibliography(citations, project, profile), null);
  }
});

// --- the worker ---

const page = (id: string) => ({ id, width: 10, height: 20, new: true });
const report = (ids: string[], change: Partial<EngineReport> = {}): EngineReport => ({
  paused: false, pages: ids.map(page), diagnostics: [], passes: 1, resumed_pages: 0, settled: true, ...change
});

function workerFixture(build: (files: Map<string, string>, host: TexEngineHost) => EngineReport) {
  const messages: EngineResponse[] = [];
  const log: string[] = [];
  const offline = { value: false };
  const services: EngineWorkerServices = {
    bibliography: async () => null,
    async start(_module, host) {
      log.push("start");
      const files = new Map<string, string>();
      return {
        formatKey: () => "key",
        open: (entry: string) => { log.push(`open ${entry}`); },
        setFile: (name: string, data: Uint8Array) => { files.set(name, text(data)); },
        removeFile: (name: string) => { files.delete(name); },
        build: () => build(files, host),
        pageFiles: (ids: string[]) => ids.map((id) => { log.push(`pdf ${id}`); return bytes(id); }),
        sourceMap: () => ({ files: ["main.tex"], runs: [] }),
        documentFile: () => bytes("%PDF")
      };
    },
    fetchFile: async (url) => {
      log.push(`fetch ${url}`);
      if (offline.value) throw new Error("no network");
      return bytes(url);
    },
    readFile: (url) => { log.push(`read ${url}`); return bytes(url); },
    draw: async (pdf, width) => ({ bitmap: { width } as ImageBitmap, text: text(pdf) }),
    post: (message) => { messages.push(message); },
    now: () => 0,
    nextTask: turn
  };
  const worker = new TexEngineWorker(services);
  const last = async (type: EngineResponse["type"], id: number) => {
    for (let round = 0; round < 50; round++) {
      const found = messages.find((message) => message.type === type && "id" in message && message.id === id);
      if (found) return found as never;
      await turn();
    }
    throw new Error(`No ${type} for ${id}: ${JSON.stringify(messages)}`);
  };
  const initialize = (cached = new Map<string, Uint8Array>()) =>
    worker.handle({ type: "initialize", module, index, filesUrl: "/texmf", cached });
  const send = (
    id: number, files: Record<string, string>, removed: string[] = [], entry = "main.tex", fresh = false
  ) =>
    worker.handle({
      type: "build", id, entry, removed, fresh, epochSeconds: 0,
      files: Object.fromEntries(Object.entries(files).map(([name, value]) => [name, bytes(value)]))
    });
  return { worker, services, messages, log, offline, last, initialize, send };
}

test("the worker regenerates a derived .bbl on edits and gives a supplied file precedence", async () => {
  const { services, initialize, send, last } = workerFixture((files) => {
    const supplied = files.has("main.bbl");
    return report([files.get("main.bbl") ?? "missing"], {
      biber: { file: "main.bbl", control: files.get("main.tex")!, supplied },
      diagnostics: supplied ? [] : [{ level: "warning", file: null, line: null, message: "add main.bbl" }]
    });
  });
  let calls = 0;
  services.bibliography = async (control, files) => {
    calls++;
    assert.equal(files.has("main.bbl"), false);
    return files.has("works.bib") ? bytes(control + text(files.get("works.bib")!)) : null;
  };
  const built = async (id: number) => (await last("built", id) as { build: EngineBuild }).build;
  initialize();
  send(1, { "main.tex": "A", "works.bib": "1" });
  const first = await built(1);
  assert.equal(first.pages[0].id, "A1");
  assert.equal(first.passes, 2);
  assert.equal("biber" in first, false);
  send(2, { "works.bib": "2" });
  assert.equal((await built(2)).pages[0].id, "A2");
  send(3, { "main.tex": "B" });
  assert.equal((await built(3)).pages[0].id, "B2");
  send(4, {}, ["works.bib"]);
  assert.equal((await built(4)).diagnostics[0].message, "add main.bbl");
  send(5, { "main.bbl": "provided", "works.bib": "3" });
  assert.equal((await built(5)).pages[0].id, "provided");
  assert.equal(calls, 4);
  send(6, {}, ["main.bbl"]);
  assert.equal((await built(6)).pages[0].id, "B3");
});

test("a late bibliography cannot replace a project file supplied by a newer request", async () => {
  const { services, initialize, send, last } = workerFixture((files) =>
    report([files.get("main.bbl") ?? "missing"], {
      biber: { file: "main.bbl", control: "one", supplied: files.has("main.bbl") }
    }));
  let finish!: (result: Uint8Array) => void;
  const started = new Promise<void>((ready) => {
    services.bibliography = () => new Promise((resolve) => { finish = resolve; ready(); });
  });
  initialize();
  send(1, { "main.tex": "A" });
  await started;
  send(2, { "main.bbl": "provided" });
  finish(bytes("obsolete"));
  await last("abandoned", 1);
  const { build } = await last("built", 2) as { build: EngineBuild };
  assert.equal(build.pages[0].id, "provided");
});

test("a bibliography that changes the control file is discarded without looping", async () => {
  const { services, initialize, send, last } = workerFixture((files) => {
    const supplied = files.has("main.bbl");
    return report([supplied ? "stale" : "missing"], {
      biber: { file: "main.bbl", control: supplied ? "two" : "one", supplied }
    });
  });
  services.bibliography = async () => bytes("one");
  initialize();
  send(1, { "main.tex": "A" });
  const { build } = await last("built", 1) as { build: EngineBuild };
  assert.equal(build.pages[0].id, "missing");
  assert.equal(build.passes, 3);
});

test("the worker keeps the instance and makes the PDF of a page once", async () => {
  const { worker, log, last, initialize, send } = workerFixture((files) =>
    report([...files.get("main.tex")!].map((id) => id)));
  send(1, { "main.tex": "ab" });
  initialize();
  const first: { build: EngineBuild } = await last("built", 1);
  assert.equal(first.build.cold, true);
  worker.handle({ type: "draw", id: 2, page: "a", width: 30 });
  assert.equal((await last("drawn", 2) as { drawing: { text: string } }).drawing.text, "a");
  send(3, { "main.tex": "ac" });
  const second: { build: EngineBuild } = await last("built", 3);
  assert.equal(second.build.cold, false);
  for (const [id, name] of [[4, "a"], [5, "c"], [6, "b"]] as const) {
    worker.handle({ type: "draw", id, page: name, width: 30 });
  }
  await last("drawn", 4);
  await last("drawn", 5);
  assert.match((await last("failed", 6) as { error: string }).error, /not there any more/);
  worker.handle({ type: "document", id: 7 });
  assert.equal(text((await last("document", 7) as { data: Uint8Array }).data), "%PDF");
  assert.deepEqual(log, [
    `fetch /texmf/files/${digest("a")}.bin`, `fetch /texmf/files/${digest("0")}.bin`,
    "start", "open main.tex", "pdf a", "pdf c"
  ]);
});

test("files are read once, and those of an earlier worker not at all", async () => {
  const { messages, log, last, initialize, send } = workerFixture((_files, host) => {
    assert.equal(host.find("tex", "missing.sty"), null);
    assert.equal(host.find("tfm", "cmr10.tfm")?.path, "/texmf/fonts/tfm/cm/cmr10.tfm");
    assert.ok(host.find("tfm", "cmr10.tfm"));
    return report(["a"]);
  });
  initialize(new Map([[digest("0"), bytes("format")], [digest("a"), bytes("style")]]));
  send(1, { "main.tex": "" });
  await last("built", 1);
  assert.deepEqual(log, ["start", "open main.tex", `read /texmf/files/${digest("c")}.bin`]);
  assert.deepEqual(messages.filter(({ type }) => type === "file").map((message) => "digest" in message && message.digest), [digest("c")]);
});

test("a failed download of the format is tried again by the next build", async () => {
  const { offline, last, initialize, send } = workerFixture(() => report(["a"]));
  offline.value = true;
  initialize();
  send(1, { "main.tex": "" });
  assert.equal((await last("failed", 1) as { error: string }).error,
    "Could not load the LaTeX format: no network");
  offline.value = false;
  send(2, { "main.tex": "x" });
  await last("built", 2);
});

test("a crash gives a message and the next build a new instance with all files", async () => {
  const { log, last, initialize, send } = workerFixture((files) => {
    if (files.get("main.tex") === "deep") throw new TexEngineCrash("nested too deeply");
    return report([[...files.keys()].sort().join()]);
  });
  initialize();
  send(1, { "main.tex": "deep", "part.tex": "" });
  assert.match((await last("failed", 1) as { error: string }).error, /nested too deeply/);
  send(2, { "main.tex": "fine", "other.tex": "" }, ["part.tex"]);
  const { build }: { build: EngineBuild } = await last("built", 2);
  assert.equal(build.pages[0].id, "main.tex,other.tex");
  assert.deepEqual(log.filter((entry) => !entry.startsWith("fetch")), ["start", "open main.tex", "start", "open main.tex"]);
});

test("another project starts without the files that the last one has written", async () => {
  const { log, last, initialize, send } = workerFixture(() => report(["a"]));
  initialize();
  send(1, { "main.tex": "one" });
  await last("built", 1);
  send(2, { "main.tex": "two" });
  await last("built", 2);
  send(3, { "main.tex": "other" }, [], "main.tex", true);
  const { build }: { build: EngineBuild } = await last("built", 3);
  assert.equal(build.cold, true);
  assert.deepEqual(log.filter((entry) => !entry.startsWith("fetch")), ["start", "open main.tex", "open main.tex"]);
});

test("a paused build goes on, or ends when it is abandoned", async () => {
  let parts = 0;
  const { worker, messages, last, initialize, send } = workerFixture(() =>
    ++parts < 3 ? report(["a"], { paused: true }) : report(["a", "b"]));
  initialize();
  send(1, { "main.tex": "" });
  await last("built", 1);
  assert.equal(messages.filter(({ type }) => type === "progress").length, 2);
  parts = 0;
  send(2, { "main.tex": "x" });
  await last("progress", 2);
  worker.handle({ type: "abandon", id: 2 });
  // Pages without a PDF file wait for the next build.
  worker.handle({ type: "draw", id: 3, page: "b", width: 1 });
  await last("abandoned", 2);
  assert.equal(messages.some((message) => message.type === "drawn"), false);
  send(4, { "main.tex": "y" });
  await last("built", 4);
  await last("drawn", 3);
});

test("a document without pages and old TeX files are errors", async () => {
  const empty = workerFixture(() => report([], {
    diagnostics: [{ level: "error", file: "main.tex", line: 3, message: "Undefined control sequence" }]
  }));
  empty.initialize();
  empty.send(1, { "main.tex": "" });
  assert.equal((await empty.last("failed", 1) as { error: string }).error,
    "The document has no pages: main.tex:3: Undefined control sequence");
  const old = workerFixture(() => report(["a"]));
  old.worker.handle({
    type: "initialize", module, index: { ...index, format_key: "older" }, filesUrl: "/texmf", cached: new Map()
  });
  old.send(1, { "main.tex": "" });
  assert.match((await old.last("failed", 1) as { error: string }).error, /build:tex-files/);
});

// --- the client ---

class FakeWorker implements EngineWorkerHandle {
  onmessage: EngineWorkerHandle["onmessage"] = null;
  onerror: EngineWorkerHandle["onerror"] = null;
  onmessageerror: EngineWorkerHandle["onmessageerror"] = null;
  terminated = false;
  requests: EngineRequest[] = [];
  answerAbandon = true;
  postMessage(request: EngineRequest) {
    this.requests.push(request);
    if (request.type === "abandon" && this.answerAbandon) this.send({ type: "abandoned", id: request.id });
  }
  terminate() { this.terminated = true; }
  send(message: EngineResponse) { this.onmessage?.({ data: message } as MessageEvent<EngineResponse>); }
  builds() {
    return this.requests.filter((request) => request.type === "build");
  }
}

function clientFixture(times: Partial<EngineTimes> = {}) {
  const workers: FakeWorker[] = [];
  const assets: EngineAssets = { module, index, filesUrl: "/texmf" };
  const client = new TexEngineClient(() => {
    const worker = new FakeWorker();
    workers.push(worker);
    return worker;
  }, async () => assets, { timeoutMs: 1000, abandonAfterMs: 5, silenceMs: 20, ...times });
  return { client, workers };
}

const built: EngineBuild = { ...report(["a"]), cold: true, engineMs: 1 };

test("only changed files go to the worker", async () => {
  const { client, workers } = clientFixture();
  const [main, part] = [bytes("main"), bytes("part")];
  const first = client.compile({ "main.tex": main, "part.tex": part }, "main.tex");
  await turn();
  const [worker] = workers;
  assert.deepEqual(worker.requests.map(({ type }) => type).sort(), ["build", "initialize"]);
  worker.send({ type: "built", id: worker.builds()[0].id, build: built });
  assert.equal((await first).pages.length, 1);
  assert.equal(main.byteLength, 4);
  const second = client.compile({ "main.tex": main, "new.tex": part }, "main.tex");
  await turn();
  const request = worker.builds()[1];
  assert.deepEqual([Object.keys(request.files), request.removed], [["new.tex"], ["part.tex"]]);
  worker.send({ type: "built", id: request.id, build: built });
  await second;
  client.dispose();
  assert.equal(worker.terminated, true);
  await assert.rejects(client.compile({}, "main.tex"), /disposed/);
});

test("only the first build of another project starts afresh", async () => {
  const { client, workers } = clientFixture();
  const build = async (text: string) => {
    const result = client.compile({ "main.tex": bytes(text) }, "main.tex");
    await turn();
    const request = workers[0].builds().at(-1)!;
    workers[0].send({ type: "built", id: request.id, build: built });
    await result;
    return request.fresh;
  };
  const first = await build("a");
  client.startAfresh();
  assert.deepEqual([first, await build("b"), await build("c")], [false, true, false]);
  client.dispose();
});

test("newer text ends a slow build but not the worker", async () => {
  const { client, workers } = clientFixture();
  const slow = client.compile({ "main.tex": bytes("1") }, "main.tex");
  const middle = client.compile({ "main.tex": bytes("2") }, "main.tex");
  const newest = client.compile({ "main.tex": bytes("3") }, "main.tex");
  await assert.rejects(slow, { name: "AbortError" });
  await assert.rejects(middle, { name: "AbortError" });
  const [worker] = workers;
  assert.equal(worker.terminated, false);
  const requests = worker.builds();
  assert.deepEqual(requests.map((request) => text(request.files["main.tex"])), ["1", "3"]);
  worker.send({ type: "built", id: requests[1].id, build: built });
  await newest;
  client.dispose();
});

test("a build that ends soon after newer text is still used", async () => {
  const { client, workers } = clientFixture({ abandonAfterMs: 500 });
  const quick = client.compile({ "main.tex": bytes("1") }, "main.tex");
  client.supersede();
  await turn();
  workers[0].send({ type: "built", id: workers[0].builds()[0].id, build: built });
  assert.equal((await quick).pages.length, 1);
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(workers[0].requests.some(({ type }) => type === "abandon"), false);
  client.dispose();
});

test("a silent worker is replaced and the next one gets the TeX files", async () => {
  const { client, workers } = clientFixture();
  const endless = client.compile({ "main.tex": bytes("loop") }, "main.tex");
  workers[0].answerAbandon = false;
  await turn();
  workers[0].send({ type: "file", digest: digest("a"), data: bytes("style") });
  client.supersede();
  await assert.rejects(endless, { name: "AbortError" });
  assert.equal(workers[0].terminated, true);
  const next = client.compile({ "main.tex": bytes("fine") }, "main.tex");
  await turn();
  const initialize = workers[1].requests.find(({ type }) => type === "initialize");
  assert.ok(initialize?.type === "initialize");
  assert.deepEqual([...initialize.cached.keys()], [digest("a")]);
  const [request] = workers[1].builds();
  workers[1].send({ type: "built", id: request.id, build: built });
  await next;
  client.dispose();
});

test("a build without an end is stopped after the time limit", async () => {
  const { client, workers } = clientFixture({ timeoutMs: 10 });
  const endless = client.compile({ "main.tex": bytes("loop") }, "main.tex");
  await assert.rejects(endless, /timed out after 10 ms/);
  assert.equal(workers[0].terminated, true);
  await assert.rejects(client.draw("a", 10), /compiled first/);
  client.dispose();
});

test("missing files of the engine are reported and loaded again later", async () => {
  let ready = false;
  const workers: FakeWorker[] = [];
  const client = new TexEngineClient(() => {
    workers.push(new FakeWorker());
    return workers.at(-1)!;
  }, async () => {
    if (!ready) throw new Error("The TeX files were not built");
    return { module, index, filesUrl: "/texmf" };
  });
  await assert.rejects(client.compile({}, "main.tex"), /not built/);
  ready = true;
  const build = client.compile({}, "main.tex");
  await turn();
  workers[1].send({ type: "built", id: workers[1].builds()[0].id, build: built });
  await build;
  client.dispose();
});
