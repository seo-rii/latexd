// Prepares pdfTeX, LaTeX packages and fonts for the browser.
//
//   node web/scripts/build-tex.mjs <engine directory> [<output directory>]
//
// The engine directory is what `web/tex/compile.sh` wrote. Packages and fonts are taken from the TeX
// Live installation that `kpsewhich` belongs to. See `web/tex/README.md`.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { TexEngine } from "../apps/viewer/src/lib/tex/engine.ts";
import { PROJECT, runTex } from "../apps/viewer/src/lib/tex/system.ts";

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const settings = path.join(web, "tex");
const engine = process.argv[2];
const output = path.resolve(process.argv[3] ?? path.join(web, "apps/viewer/static/tex"));
if (!engine) {
  throw new Error("usage: build-tex.mjs <engine directory> [<output directory>]");
}

/**
 * Packages and font families with more than this many bytes are left out, apart from the listed
 * packages and the fonts that every document may use.
 */
const LARGE_PACKAGE = 700_000;
const LARGE_PACKAGES = new Set([
  "babel", "base", "beamer", "biblatex", "caption", "circuitikz", "doclicense", "glossaries", "hyperref",
  "koma-script", "l3kernel", "libertine", "mhchem", "pdfx", "pgf", "pgfplots", "ucs", "unicode-data", "xypic"
]);
const LARGE_FONTS = 2_000_000;
const LARGE_FONT_FAMILIES = new Set([
  "fontawesome5", "libertine", "libertinust1math", "mathabx-type1", "mnsymbol", "nanumtype1", "newpx", "newtx", "newtxsf",
  "stix", "stix2-type1", "tipa", "txfonts"
]);
/** Packages whose fonts every document may use. */
const FONT_PACKAGES = "texlive-base texlive-latex-base texlive-latex-recommended texlive-fonts-recommended cm-super cm-super-minimal lmodern tex-gyre".split(" ");
/** Files next to packages that only other engines and programs read. */
const UNUSED = /\.(4ht|cmap|mld|lua|eps|ps|swf|mp4|gz|js|html|xml|xsl|csl|py|md|ltxml|fontspec|bdf|cwl|svg|mkiv)$/i;
const TYPES = {
  tex: { test: (name) => !UNUSED.test(name) },
  fonts: /\.(tfm|vf|pfb|enc|map)$/,
  bibtex: /\.(bst|bib|csf)$/
};
const PACK_BYTES = 400_000;
/** Fonts are large and documents use few of the ones in a family. */
const FONT_PACK_BYTES = 120_000;

const variable = (name) => execFileSync("kpsewhich", ["-var-value", name], { encoding: "utf8" }).trim();
const roots = [variable("TEXMFDIST"), "/usr/share/texmf"].filter((root) => existsSync(root));

/** Files under a directory as [relative name, absolute name], following links. */
function* walk(directory, prefix = "") {
  for (const name of readdirSync(directory).sort()) {
    const absolute = path.join(directory, name);
    const found = statSync(absolute, { throwIfNoEntry: false });
    if (found?.isDirectory()) {
      yield* walk(absolute, `${prefix}${name}/`);
    } else if (found?.isFile()) {
      yield [`${prefix}${name}`, absolute, found.size];
    }
  }
}

/** Font files of the packages that every document may use. */
function commonFonts() {
  const names = new Set();
  for (const name of FONT_PACKAGES) {
    let listed = "";
    try {
      listed = execFileSync("dpkg-query", ["-L", name], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    } catch {
      console.warn(`the package ${name} is not installed`);
    }
    for (const line of listed.split("\n")) {
      const found = /\/(?:texmf-dist|texmf)\/(fonts\/.+)$/.exec(line);
      if (found) {
        names.add(found[1]);
      }
    }
  }
  return names;
}

function collect() {
  const files = new Map();
  const offer = (name, absolute, size) => {
    const guest = `/texmf/${name}`;
    if (!files.has(guest)) {
      files.set(guest, { absolute, size });
    }
  };
  const leftOut = [];
  const common = commonFonts();
  for (const root of roots) {
    for (const kind of ["tex/latex", "tex/generic", "tex/plain", "bibtex"]) {
      const directory = path.join(root, kind);
      if (!existsSync(directory)) {
        continue;
      }
      const types = TYPES[kind.split("/")[0]];
      for (const name of readdirSync(directory).sort()) {
        if (!statSync(path.join(directory, name)).isDirectory()) {
          continue;
        }
        if (kind === "bibtex" && name === "bib") {
          continue;
        }
        const found = Array.from(walk(path.join(directory, name))).filter(([file]) => types.test(file));
        const size = found.reduce((sum, [, , bytes]) => sum + bytes, 0);
        if (kind !== "bibtex" && size > LARGE_PACKAGE && !LARGE_PACKAGES.has(name)) {
          leftOut.push(name);
          continue;
        }
        for (const [file, absolute, bytes] of found) {
          if (bytes > LARGE_PACKAGE && kind === "bibtex") {
            continue;
          }
          offer(`${kind}/${name}/${file}`, absolute, bytes);
        }
      }
    }
  }
  // Figures of MetaPost are drawn by a part of ConTeXt.
  for (const name of ["supp-mis.mkii", "supp-pdf.mkii"]) {
    const absolute = path.join(roots[0], "tex/context/base/mkii", name);
    if (existsSync(absolute)) {
      offer(`tex/context/base/mkii/${name}`, absolute, statSync(absolute).size);
    }
  }
  // Fonts are in a directory for every supplier, with one for every family in it.
  const fonts = [];
  const familySizes = new Map();
  for (const root of roots) {
    for (const kind of ["tfm", "vf", "type1", "enc", "map"]) {
      const directory = path.join(root, "fonts", kind);
      if (!existsSync(directory)) {
        continue;
      }
      for (const [file, absolute, size] of walk(directory)) {
        const name = `fonts/${kind}/${file}`;
        if (!TYPES.fonts.test(file)) {
          continue;
        }
        const parts = file.split("/");
        const family = parts[Math.min(1, parts.length - 2)] ?? "";
        const isCommon = common.has(name);
        fonts.push({ name, absolute, size, family, isCommon });
        if (!isCommon) {
          familySizes.set(family, (familySizes.get(family) ?? 0) + size);
        }
      }
    }
  }
  const isLarge = (family) => familySizes.get(family) > LARGE_FONTS && !LARGE_FONT_FAMILIES.has(family);
  for (const { name, absolute, size, family, isCommon } of fonts) {
    if (isCommon || !isLarge(family)) {
      offer(name, absolute, size);
    }
  }
  console.log(`large font families that were left out: ${[...familySizes.keys()].filter(isLarge).join(", ")}`);
  console.log(`large packages that were left out: ${leftOut.join(", ")}`);
  return files;
}

const files = collect();
const generated = new Map();
const generate = (name, content) => {
  const bytes = Buffer.from(content);
  generated.set(name, bytes);
  files.set(name, { size: bytes.length });
};
generate("/cnf/texmf.cnf", readFileSync(path.join(settings, "texmf.cnf")));
generate("/bin/pdftex", "");
generate("/bin/bibtex", "");
const configuration = execFileSync("kpsewhich", ["pdftexconfig.tex"], { encoding: "utf8" }).trim();
generate("/texmf-var/tex/generic/config/pdftexconfig.tex", readFileSync(configuration));
generate("/texmf-var/tex/generic/config/language.dat", "english hyphen.tex\n=usenglish\n=USenglish\n=american\nnohyphenation zerohyph.tex\n");
generate("/texmf-var/tex/generic/config/language.def", "\\addlanguage{USenglish}{hyphen}{}{2}{3}\n\\addlanguage{nohyphenation}{zerohyph}{}{2}{3}\n\\uselanguage{USenglish}\n");
const available = new Set(Array.from(files.keys(), (name) => name.slice(name.lastIndexOf("/") + 1)));
const map = readFileSync(execFileSync("kpsewhich", ["pdftex.map"], { encoding: "utf8" }).trim(), "latin1");
generate("/texmf-var/fonts/map/pdftex.map", map.split("\n").filter((line) => {
  const font = /<<?([^\s<]+\.pf[ab])/.exec(line);
  return font && available.has(font[1]);
}).join("\n").concat("\n"));

const used = new Set();
const directories = new Set();
const listings = new Map();
const refresh = () => {
  directories.clear();
  listings.clear();
  for (const name of files.keys()) {
    for (let parent = path.dirname(name); parent !== "/"; parent = path.dirname(parent)) {
      directories.add(parent);
    }
  }
  for (const root of ["/texmf", "/texmf-var"]) {
    const lines = ["% ls-R -- filename database for kpathsea; do not change this line."];
    let last = null;
    for (const name of [...files.keys()].filter((name) => name.startsWith(`${root}/`)).sort(byDirectory)) {
      if (path.dirname(name) !== last) {
        last = path.dirname(name);
        lines.push("", `.${last.slice(root.length)}:`);
      }
      lines.push(path.basename(name));
    }
    listings.set(`${root}/ls-R`, Buffer.from(lines.join("\n")));
  }
};
function byDirectory(left, right) {
  const [a, b] = [path.dirname(left), path.dirname(right)];
  return a === b ? (left < right ? -1 : 1) : (a < b ? -1 : 1);
}
refresh();
const library = {
  size: (name) => files.get(name)?.size ?? listings.get(name)?.length ?? null,
  isDirectory: (name) => directories.has(name),
  read(name) {
    if (listings.has(name)) {
      return listings.get(name);
    }
    used.add(name);
    return generated.get(name) ?? readFileSync(files.get(name).absolute);
  }
};
const environment = { TEXMFCNF: "/cnf", HOME: PROJECT, SELFAUTOLOC: "/bin", SELFAUTODIR: "/", SELFAUTOPARENT: "/" };
const compile = (name) => new WebAssembly.Module(readFileSync(path.join(engine, name)));
const tex = compile("pdftex.wasm");

console.log("generating the LaTeX format");
const format = runTex(tex, library, {
  arguments: ["/bin/pdftex", "-ini", "-etex", "-jobname=pdflatex", "-progname=pdflatex", "-interaction=nonstopmode", "*pdflatex.ini"],
  environment, inputs: new Map(), now: Date.now()
});
const dumped = format.outputs.get(`${PROJECT}/pdflatex.fmt`);
if (format.exitCode !== 0 || !dumped) {
  const errors = format.terminal.match(/^!.*$/gm) ?? [format.terminal.slice(-2000)];
  throw new Error(`cannot generate the format:\n${errors.join("\n")}`);
}
generate("/texmf-var/web2c/pdflatex.fmt", dumped);
refresh();

// What these documents need is loaded at the start, everything else when a document asks for it.
used.clear();
const programs = { tex, bibtex: () => compile("bibtex.wasm"), library, environment };
const example = path.join(web, "apps/viewer/src/lib/tex/example");
const samples = [
  Object.fromEntries(readdirSync(example).map((name) => [name, readFileSync(path.join(example, name))])),
  { "main.tex": readFileSync(path.join(settings, "common.tex")) }
];
for (const sample of samples) {
  const build = await new TexEngine(programs).build(sample, "main.tex");
  const errors = build.messages.filter(({ severity }) => severity === "error");
  if (!build.pdf || errors.length) {
    throw new Error(`cannot build a sample: ${JSON.stringify(errors)}\n${build.log.slice(-2000)}`);
  }
}

rmSync(output, { recursive: true, force: true });
mkdirSync(output, { recursive: true });
const publish = (name, extension, bytes) => {
  const hash = createHash("sha256").update(bytes).digest("hex").slice(0, 10);
  const file = `${name}-${hash}.${extension}`;
  writeFileSync(path.join(output, file), bytes);
  return file;
};
const contents = (name) => generated.get(name) ?? readFileSync(files.get(name).absolute);
// Web servers compress text, so the packs are named as if they were text.
const packs = [];
const addPack = (label, names) => {
  const listed = [];
  for (const name of names) {
    if (listed.at(-1)?.[0] !== path.dirname(name)) {
      listed.push([path.dirname(name), []]);
    }
    listed.at(-1)[1].push(path.basename(name), files.get(name).size);
  }
  const bytes = Buffer.concat(names.map(contents));
  packs.push({ name: publish(label, "txt", bytes), size: bytes.length, directories: listed });
};
addPack("core", [...files.keys()].filter((name) => used.has(name)).sort(byDirectory));
const groups = new Map();
for (const name of [...files.keys()].filter((name) => !used.has(name)).sort(byDirectory)) {
  // The package that a file belongs to, such as `tex/latex/siunitx`.
  const parts = name.split("/").slice(2);
  const key = parts.slice(0, parts[0] === "fonts" ? 4 : 3).join("-");
  groups.set(key, [...(groups.get(key) ?? []), name]);
}
for (const [key, names] of groups) {
  const limit = key.startsWith("fonts-type1") ? FONT_PACK_BYTES : PACK_BYTES;
  let pack = [];
  let size = 0;
  for (const name of names) {
    if (pack.length && size + files.get(name).size > limit) {
      addPack(key, pack);
      pack = [];
      size = 0;
    }
    pack.push(name);
    size += files.get(name).size;
  }
  addPack(key, pack);
}
const engineBytes = readFileSync(path.join(engine, "pdftex.wasm"));
writeFileSync(path.join(output, "index.json"), JSON.stringify({
  engine: { name: publish("pdftex", "wasm", engineBytes), size: engineBytes.length },
  bibtex: { name: publish("bibtex", "wasm", readFileSync(path.join(engine, "bibtex.wasm"))) },
  environment,
  core: 0,
  packs
}));
// For the daemon, which looks for engines under these names.
mkdirSync(path.join(output, "engines"));
writeFileSync(path.join(output, "engines", "pdftex.wasm"), engineBytes);
writeFileSync(path.join(output, "README.txt"), readFileSync(path.join(settings, "NOTICE.txt")));
const total = packs.reduce((sum, pack) => sum + pack.size, 0);
console.log(`${files.size} files in ${packs.length} packs, ${(total / 1e6).toFixed(1)} MB, core ${(packs[0].size / 1e6).toFixed(1)} MB`);
