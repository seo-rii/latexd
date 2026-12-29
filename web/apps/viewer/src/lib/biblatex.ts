// A small biblatex backend for the browser. Only accept control files whose
// complete settings we have checked. Unknown options, templates and versions
// leave the project's request for a finished .bbl in place.

type Project = ReadonlyMap<string, Uint8Array>;
type Order = "none" | "nty";
type Entry = { key: string; family: string; lines: string[] };

// SHA-256 of the control file before <bcf:bibdata and after </bcf:section>.
// To reproduce, use biblatex 3.19–3.21 with backend=biber,style=numeric,sorting=...
// on an article with one local resource, \cite and \printbibliography.
// This pins the data model, options and sorting templates independently of
// the resource paths and citation keys.
type Profile = { order: Order; version: "3.2" | "3.3" };
const profiles = new Map<string, Profile>([
  ["22b9505ab8a0c707bc20749fbba0dda5e70def2e5f131cfd38b47bf825ccdf1c", { order: "none", version: "3.2" }],
  ["024109e5c0419876c15a6321cd0a110f2d2e8f013601e009e644ea7e1857e190", { order: "nty", version: "3.2" }],
  ["4d82a5340f7bdf13da1cf8eec1dee96ccd8845429372b86a1c170b991c885ef5", { order: "none", version: "3.3" }],
  ["4acf939e7016bdbb71a2d46a74ec0034693b9c74c3e5000c792084859e3c1fd6", { order: "nty", version: "3.3" }],
  ["0779fe4bbb3c51d58274b95175fd7540396d842a89a17628d0a79fcff985f6cc", { order: "none", version: "3.3" }],
  ["3fae28c08088b81b12a2b2972aa0497274c362cda922e42bb8af3411c0bbfa62", { order: "nty", version: "3.3" }]
]);

export async function makeBibliography(control: string, project: Project) {
  const start = control.indexOf("<bcf:bibdata");
  const endTag = "</bcf:section>";
  const end = control.lastIndexOf(endTag);
  const close = "</bcf:controlfile>\n";
  if (start < 0 || end < start || !control.endsWith(close) || !globalThis.crypto?.subtle) return null;

  // biblatex writes data lists in print order. Only collapse byte-identical
  // copies of the pinned template, apart from their section numbers.
  const marker = '  <bcf:datalist section="';
  const [templates, ...lists] = control.slice(end + endTag.length, -close.length).split(marker);
  const printed = new Set<number>();
  let template = "";
  for (const list of lists) {
    const id = Number(list.slice(0, list.indexOf('"')));
    template ||= list.slice(list.indexOf('"'));
    if (!Number.isSafeInteger(id) || id < 0 || list !== id + template || printed.has(id)) return null;
    printed.add(id);
  }
  if (!printed.size) return null;
  const settings = control.slice(0, start) + templates + marker + "0" + template + close;
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(settings));
  const profile = profiles.get(Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join(""));
  return profile ? numericBibliography(control.slice(start, end), project, profile, printed) : null;
}

// The variable part of the control file has a fixed grammar. No entities,
// remote data or wildcard file names. The worker bounds the control to 256 KiB.
export function numericBibliography(
  citations: string, project: Project, { order, version }: Profile, printed?: ReadonlySet<number>
) {
  const blocks = citations.split("</bcf:section>").map((block) => block.trim().split("\n").map((line) => line.trim()));
  if (blocks.length % 2 === 0) return null;
  const sections = [blocks[0]];
  // Each refsection returns to section zero. Its citation order continues
  // across these boundaries even when that section has no bibliography.
  for (let i = 1; i < blocks.length; i += 2) {
    const resumed = blocks[i + 1];
    if (blocks[i][0] !== `<!-- SECTION ${sections.length} -->`
      || resumed[0] !== "<!-- SECTION 0 (cont.) -->" || resumed[1] !== '<bcf:section number="0">') return null;
    sections.push(blocks[i].slice(1));
    sections[0].push(...resumed.slice(2));
  }
  if (printed && [...printed].some((id) => id >= sections.length)) return null;

  // Charge each distinct database once, but bound repeated output too.
  const cache = new Map<string, Map<string, Entry>>();
  let remaining = 512 * 1024;
  let records = 0;
  let emitted = 0;
  const output = ["% $ biblatex auxiliary file $", `% $ biblatex bbl format version ${version} $`];
  const context = version === "3.3" ? "global//global/global/global" : "global//global/global";
  for (const [id, lines] of sections.entries()) {
    const endData = lines.indexOf("</bcf:bibdata>");
    if (lines[0] !== `<bcf:bibdata section="${id}">` || endData < 1
      || lines[endData + 1] !== `<bcf:section number="${id}">`) return null;
    const database = new Map<string, Entry>();
    const sources = new Set<string>();
    for (const line of lines.slice(1, endData)) {
      // An explicit \begin{refsection}[...] omits the glob attribute.
      const source = /^<bcf:datasource type="file" datatype="bibtex"( glob="false")?>([a-zA-Z0-9_./-]+\.bib)<\/bcf:datasource>$/.exec(line);
      if (!source || (!id && !source[1])) return null;
      const path = source[2];
      if (sources.has(path) || path.split("/").some((part) => !part || part === "." || part === "..")) return null;
      sources.add(path);
      let file = cache.get(path);
      if (!file) {
        const data = project.get(path);
        if (!data || data.length > remaining) return null;
        remaining -= data.length;
        file = new Map();
        if (!readEntries(new TextDecoder().decode(data), version, file)) return null;
        records += file.size;
        if (records > 256) return null;
        cache.set(path, file);
      }
      for (const [key, entry] of file) {
        if (database.has(key)) return null;
        database.set(key, entry);
      }
    }
    const entries = citedEntries(lines.slice(endData + 2), database, order);
    if (!entries) return null;
    if (!entries.length) continue;
    emitted += entries.length;
    if (emitted > 256 || (printed && !printed.has(id))) return null;
    output.push(`\\refsection{${id}}`, `\\datalist[entry]{${order}/${context}}`,
      ...entries.flatMap((e) => e.lines), "\\enddatalist", "\\endrefsection");
  }
  return emitted ? new TextEncoder().encode([...output, "\\endinput", ""].join("\n")) : null;
}

function citedEntries(lines: string[], database: Map<string, Entry>, order: Order) {
  const cited = new Map<string, Entry>();
  let lastOrder = 0;
  let lastIndex = 0;
  for (const line of lines) {
    const key = /^<bcf:citekey order="(\d{1,8})" intorder="(\d{1,8})">([a-zA-Z0-9.:_-]+)<\/bcf:citekey>$/.exec(line);
    if (!key) return null;
    const [, group, index, name] = key;
    if (Number(group) < lastOrder || Number(group) === 0 || Number(index) < 1
      || (Number(group) === lastOrder && Number(index) <= lastIndex)) return null;
    [lastOrder, lastIndex] = [Number(group), Number(index)];
    const entry = database.get(name);
    if (!entry) return null;
    cited.set(name, entry);
  }
  const entries = [...cited.values()];
  if (order === "nty") {
    // With distinct, plain Latin first surnames the default name-title-year
    // template never needs a title, year or locale-dependent tie breaker.
    if (new Set(entries.map((e) => e.family)).size !== entries.length) return null;
    entries.sort((a, b) => a.family < b.family ? -1 : a.family > b.family ? 1 : 0);
  }
  return entries;
}

// Read the entire database, including uncited entries. Fail closed on macros,
// duplicate fields or keys, nested markup and unknown record syntax.
function readEntries(text: string, version: Profile["version"], entries: Map<string, Entry>): boolean {
  let at = 0;
  function take(pattern: RegExp) {
    pattern.lastIndex = at;
    const match = pattern.exec(text);
    if (match) at = pattern.lastIndex;
    return match;
  }
  take(/\s*/y);
  while (at < text.length) {
    const header = take(/@(article|book)\s*\{\s*([a-z0-9.:_-]{1,128})\s*,\s*/iy);
    if (!header || entries.size >= 256 || entries.has(header[2])) return false;
    const fields = new Map<string, string>();
    while (!take(/\}\s*/y)) {
      const field = take(/([a-z]+)\s*=\s*(?:\{([^{}]{1,512})\}|"([^"]{1,512})"|(\d+))\s*/iy);
      if (!field) return false;
      const name = field[1].toLowerCase().replace(/^journal$/, "journaltitle");
      const value = (field[2] ?? field[3] ?? field[4]).trim();
      // These values will be read by TeX. Never copy TeX control characters.
      if (fields.has(name) || !/^[a-zA-Z0-9][a-zA-Z0-9 .,:!?()'-]*$/.test(value)) return false;
      fields.set(name, value);
      if (!take(/,\s*/y) && text[at] !== "}") return false;
    }
    const entry = formatEntry(header[1].toLowerCase(), header[2], fields, version);
    if (!entry) return false;
    entries.set(entry.key, entry);
  }
  return true;
}

function formatEntry(
  type: string, key: string, fields: Map<string, string>, version: Profile["version"]
): Entry | null {
  const common = ["title", "author", "year"];
  const allowed = type === "article"
    ? [...common, "journaltitle", "pages", "volume", "number"]
    : [...common, "publisher", "location"];
  if ([...fields.keys()].some((name) => !allowed.includes(name))
    || !fields.has("title") || !/^[1-9]\d{3}$/.test(fields.get("year") ?? "")
    || !fields.has(type === "article" ? "journaltitle" : "publisher")) return null;
  const names = (fields.get("author") ?? "").split(" and ");
  if (names.length > 3) return null;
  const authors: string[] = [];
  let firstFamily = "";
  for (const name of names) {
    const parts = /^([A-Z][a-z]+)(,? )([A-Z][a-z]+)$/.exec(name);
    if (!parts) return null;
    const [given, family] = parts[2] === " " ? [parts[1], parts[3]] : [parts[3], parts[1]];
    firstFamily ||= family;
    authors.push(`{{hash=${family}${given}}{family={${family}},familyi={${family[0]}\\bibinitperiod},`
      + `given={${given}},giveni={${given[0]}\\bibinitperiod}}}`);
  }
  const lines = [
    `\\entry{${key}}{${type}}{}${version === "3.3" ? "{}" : ""}`,
    `\\name{author}{${authors.length}}{}{${authors.join("")}}`,
    "\\field{labelnamesource}{author}", "\\field{labeltitlesource}{title}"
  ];
  for (const [name, value] of fields) {
    if (name === "author") continue;
    if (name === "publisher" || name === "location") {
      if (value.includes(" and ")) return null;
      lines.push(`\\list{${name}}{1}{{${value}}}`);
    } else if (name === "pages") {
      const pages = /^([1-9]\d{0,5})--([1-9]\d{0,5})$/.exec(value);
      if (!pages || Number(pages[2]) <= Number(pages[1])) return null;
      lines.push(`\\field{pages}{${pages[1]}\\bibrangedash ${pages[2]}}`,
        `\\range{pages}{${Number(pages[2]) - Number(pages[1]) + 1}}`);
    } else {
      if ((name === "volume" || name === "number") && !/^[1-9]\d{0,5}$/.test(value)) return null;
      lines.push(`\\field{${name}}{${value}}`);
    }
  }
  lines.push("\\endentry");
  return { key, family: firstFamily, lines };
}
