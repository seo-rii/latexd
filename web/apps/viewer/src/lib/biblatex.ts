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
  const end = control.indexOf(endTag, start);
  if (start < 0 || end < 0 || !globalThis.crypto?.subtle) return null;
  const settings = control.slice(0, start) + control.slice(end + endTag.length);
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(settings));
  const profile = profiles.get(Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join(""));
  return profile ? numericBibliography(control.slice(start, end), project, profile) : null;
}

// The variable part of the control file has a fixed grammar. No entities,
// remote data, wildcard file names or additional reference sections.
export function numericBibliography(citations: string, project: Project, { order, version }: Profile) {
  const lines = citations.trim().split("\n").map((line) => line.trim());
  const endData = lines.indexOf("</bcf:bibdata>");
  if (lines[0] !== '<bcf:bibdata section="0">' || endData < 2
    || lines[endData + 1] !== '<bcf:section number="0">' || lines.length < endData + 3) return null;

  // A section has one key space and one resource budget. Parse each file
  // separately so an unfinished entry cannot continue in the next file.
  const database = new Map<string, Entry>();
  const sources = new Set<string>();
  let remaining = 512 * 1024;
  for (const line of lines.slice(1, endData)) {
    const path = /^<bcf:datasource type="file" datatype="bibtex" glob="false">([a-zA-Z0-9_./-]+\.bib)<\/bcf:datasource>$/.exec(line)?.[1];
    if (!path || sources.has(path) || path.split("/").some((part) => !part || part === "." || part === "..")) return null;
    sources.add(path);
    const data = project.get(path);
    if (!data || data.length > remaining) return null;
    remaining -= data.length;
    if (!readEntries(new TextDecoder().decode(data), version, database)) return null;
  }

  const cited = new Map<string, Entry>();
  let lastOrder = 0;
  let lastIndex = 0;
  for (const line of lines.slice(endData + 2)) {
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
  // Format 3.3 adds another name template to the data list and a fourth
  // argument to each entry.
  const context = version === "3.3" ? "global//global/global/global" : "global//global/global";
  return new TextEncoder().encode([
    "% $ biblatex auxiliary file $",
    `% $ biblatex bbl format version ${version} $`,
    "\\refsection{0}",
    `\\datalist[entry]{${order}/${context}}`,
    ...entries.flatMap((e) => e.lines),
    "\\enddatalist", "\\endrefsection", "\\endinput", ""
  ].join("\n"));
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
