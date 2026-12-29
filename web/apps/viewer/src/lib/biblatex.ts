// A small biblatex backend for the browser. Only accept control files whose
// complete settings we have checked. Unknown options, templates and versions
// leave the project's request for a finished .bbl in place.

type Project = ReadonlyMap<string, Uint8Array>;
type Order = "none" | "nty";
type Entry = { key: string; family: string; lines: string[] };

// SHA-256 of the control file before <bcf:bibdata and the sorting templates
// between </bcf:section> and the first datalist. Use biblatex 3.19–3.21
// with backend=biber,style=numeric and sorting=none or nty. For mixed
// profiles, also print a bibliography in a refcontext with the other order.
// The lists themselves must match the version-specific strings below.
type Profile = { order: Order; version: "3.2" | "3.3"; mixed?: boolean };
const profiles = new Map<string, Profile>([
  ["ed6a42566ab323e19f7fab35c4663afd22dda9c440222d18064d51470a81a25f", { order: "none", version: "3.2" }],
  ["8564353730d4a70cfe173e2dffb184945e4e3df169b0e12cdb7199618eb25029", { order: "none", version: "3.2", mixed: true }],
  ["6c6d0da4d99ed1e19829cd43e5f89c1f8702fdbc78bb3929852b9e4ce47136a1", { order: "nty", version: "3.2" }],
  ["c35079274ffdf3d07075082edef4d7dab845774608484bccba3d1d10262129a8", { order: "nty", version: "3.2", mixed: true }],
  ["42e18a846b26b38c37f8dd2f11909fe7c39d60336ce43bfc0153018a01623e67", { order: "none", version: "3.3" }],
  ["644968159e302a09579703b22d65ad4053bd0d8bf7f3dfecf86bb9a367e8eb24", { order: "none", version: "3.3", mixed: true }],
  ["eac933d12cfe9ff5b64aa1f305e20c5b1982fa624befd9ac7330d5075b566956", { order: "nty", version: "3.3" }],
  ["4e37033bcc0a0be95df7347ef0e0031f62f4d97c890001d4d589b2a1fae31d58", { order: "nty", version: "3.3", mixed: true }],
  ["88a4eb29f65154e4d27e0f99b872596d00bd2a39f861b876b3c0053231a44e2f", { order: "none", version: "3.3" }],
  ["07cd8be2185f4d3e9e0120a8b4f8a099d330f8df2ad42f6247b7227d1c1fffb2", { order: "none", version: "3.3", mixed: true }],
  ["aa2e5588b1d402c54beb23fe6b07f3a18d0ad298a918741e56e7b1bdae89bda6", { order: "nty", version: "3.3" }],
  ["21a0f0d5ab35e7abf1f072685dc4333cf5f2ef444f684161e514b050d1bd04cd", { order: "nty", version: "3.3", mixed: true }]
]);

export async function makeBibliography(control: string, project: Project) {
  const start = control.indexOf("<bcf:bibdata");
  const endTag = "</bcf:section>";
  const end = control.lastIndexOf(endTag);
  const close = "</bcf:controlfile>\n";
  if (start < 0 || end < start || !control.endsWith(close) || !globalThis.crypto?.subtle) return null;

  const marker = '  <bcf:datalist section="';
  const [templates, ...lists] = control.slice(end + endTag.length, -close.length).split(marker);
  if (!lists.length) return null;
  const settings = control.slice(0, start) + templates;
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(settings));
  const profile = profiles.get(Array.from(new Uint8Array(hash), (b) => b.toString(16).padStart(2, "0")).join(""));
  return profile ? numericBibliography(control.slice(start, end), project, profile, lists) : null;
}

// A refcontext may add a list in the other order. Accept only the exact
// standard names and attributes, including the hash template added in 3.20.
function listTemplate(order: Order, context: string, version: Profile["version"]) {
  const hash = version === "3.3" ? '\n                namehashtemplatename="global"' : "";
  return `"
                name="${order}/${context}"
                type="entry"
                sortingtemplatename="${order}"
                sortingnamekeytemplatename="global"
                labelprefix=""
                uniquenametemplatename="global"
                labelalphanametemplatename="global"${hash}>
  </bcf:datalist>
`;
}

// The variable part of the control file has a fixed grammar. No entities,
// remote data or wildcard file names. The worker bounds the control to 256 KiB.
export function numericBibliography(
  citations: string, project: Project, { order, version, mixed }: Profile, lists?: readonly string[]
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
  const context = version === "3.3" ? "global//global/global/global" : "global//global/global";
  const other = order === "none" ? "nty" : "none";
  const standard = listTemplate(order, context, version);
  const alternate = mixed ? listTemplate(other, context, version) : null;
  const defaults = new Set<number>();
  const overrides = new Set<number>();
  for (const list of lists ?? []) {
    const id = Number(list.slice(0, list.indexOf('"')));
    if (!Number.isInteger(id) || id < 0 || id >= sections.length) return null;
    const requested = list === id + standard ? defaults : alternate && list === id + alternate ? overrides : null;
    if (!requested || requested.has(id)) return null;
    requested.add(id);
  }

  // Charge each distinct database once, but bound repeated output too.
  const cache = new Map<string, Map<string, Entry>>();
  let remaining = 512 * 1024;
  let records = 0;
  let emitted = 0;
  const output = ["% $ biblatex auxiliary file $", `% $ biblatex bbl format version ${version} $`];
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
    const entries = citedEntries(lines.slice(endData + 2), database);
    if (!entries) return null;
    if (!entries.length) continue;
    if (lists && !defaults.has(id) && !overrides.has(id)) return null;
    // Biber emits the alternate context first, then the default for citations
    // even if the section only requests the alternate bibliography.
    const orders: Order[] = overrides.has(id) ? [other, order] : [order];
    emitted += orders.length * entries.length;
    if (emitted > 256) return null;
    output.push(`\\refsection{${id}}`);
    for (const sorting of orders) {
      const sorted = sorting === "nty" ? byName(entries) : entries;
      if (!sorted) return null;
      output.push(`\\datalist[entry]{${sorting}/${context}}`, ...sorted.flatMap((e) => e.lines), "\\enddatalist");
    }
    output.push("\\endrefsection");
  }
  return emitted ? new TextEncoder().encode([...output, "\\endinput", ""].join("\n")) : null;
}

function citedEntries(lines: string[], database: Map<string, Entry>) {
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
  return [...cited.values()];
}

function byName(entries: Entry[]) {
  // With distinct, plain Latin first surnames the default name-title-year
  // template never needs a title, year or locale-dependent tie breaker.
  if (new Set(entries.map((e) => e.family)).size !== entries.length) return null;
  return [...entries].sort((a, b) => a.family < b.family ? -1 : a.family > b.family ? 1 : 0);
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
