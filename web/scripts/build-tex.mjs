// Prepares TeX engines, LaTeX packages and fonts for the browser.
//
//   node web/scripts/build-tex.mjs <engine directory> [<output directory>]
//
// The engine directory is what `web/tex/compile.sh` wrote. Packages and fonts are taken from the TeX
// Live installation that `kpsewhich` belongs to. See `web/tex/README.md`.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { deflateRaw } from "node:zlib";

import { TexEngine } from "../apps/viewer/src/lib/tex/engine.ts";
import { PROGRAMS } from "../apps/viewer/src/lib/tex/programs.ts";
import { FONTS, NAMES, PROJECT, runTex } from "../apps/viewer/src/lib/tex/system.ts";

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const settings = path.join(web, "tex");
const engine = process.argv[2];
const output = path.resolve(process.argv[3] ?? path.join(web, "apps/viewer/static/tex"));
if (!engine) {
  throw new Error("usage: build-tex.mjs <engine directory> [<output directory>]");
}

/**
 * Packages and font families with more than this many bytes are left out, apart from the listed ones and
 * the fonts that every document may use.
 */
const LARGE_PACKAGE = 6_000_000;
const LARGE_PACKAGES = new Set(["circuitikz", "hyph-utf8", "luaotfload"]);
/** Directories with programs for the command line that are written in Lua. */
const LUA_PROGRAMS = new Set([
  "checkcites", "context", "getmap", "glossaries", "l3build", "luafindfont", "luaotfload", "lwarp", "texdoc", "texfindpkg",
  "texlive"
]);
const LARGE_FONTS = 25_000_000;
const LARGE_FONT_FAMILIES = new Set(["nanumtype1"]);
/** Other large families of which the site only has what most documents in Latin script use. */
const REDUCED_FONT_FAMILIES = new Set(["alegreya", "fira", "lato", "montserrat", "noto", "roboto"]);
const RARE_ENCODINGS = /-(ly1|t2[abc]|t5|x2|lgr|qx|ot2|cs|l7x|il2|texnansi)(--?\w+)?\.(tfm|vf)$/i;
/** Hardly any document asks for this encoding, and it would take 12 MB. */
const UNUSED_ENCODING = /-ly1(--?\w+)?\.(tfm|vf)$/i;
/** A document has to ask for these weights. */
const RARE_WEIGHTS = /-(Hairline|Thin|ExtraLight|Light|Medium|Semi[bB]old|Heavy|ExtraBold|Black)(It|Italic)?(-.*)?\.\w+$/;
/** The usual shapes of the font that LaTeX takes for Greek letters in text. The other ones take 65 MB. */
const GREEK_FONTS = /\/cbfonts\/g(rm[ino]|rx[in]|smn|sxn|ttn)\d+\.(pfb|tfm)$/;
/** Metafont draws the fonts that TeX Live has in no other form. Of those too, large families are left out. */
const LARGE_SOURCES = 500_000;
/** The initials of `yfonts`, and what other fonts for Metafont share. */
const WANTED_SOURCES = new Set(["gothic", "cm", "modes", "sauter", "symbols"]);
/**
 * Smaller families that would still take 75 MB. They have runes, Ethiopic, the styles of old books, or letters
 * for which documents name other fonts.
 */
const RARE_FONT_FAMILIES = new Set([
  "allrunes", "coelacanth", "drm", "ethiop-t1", "garamond-libre", "inter", "ipaex-type1", "opentype/coelacanth",
  "opentype/drm", "opentype/gnu-freefont", "truetype/ektype-tanka"
]);
/** OpenType and TrueType fonts are not reduced to a few encodings, and few documents use most families. */
const LARGE_OUTLINES = 10_000_000;
const LARGE_OUTLINE_FAMILIES = new Set([
  "opentype/fandol", "opentype/fira", "opentype/gentium-tug", "opentype/lato", "opentype/newcomputermodern"
]);
/** The Korean fonts that packages choose on their own, and the usual styles of large families. */
const COMMON_OUTLINES = new RegExp([
  "/unfonts-(core/Un(Batang|Dotum|Graphic|Dinaru|Pilgi)(Bold|Light)?|extra/Un(Taza|Yetgul))\\.ttf$", "/inter/Inter-(Regular|Italic|Bold|BoldItalic)\\.otf$",
  "/(alegreya|roboto|noto)/[^/]*-(Regular|Italic|Bold|BoldItalic|Medium|Light)\\.(otf|ttf)$"
].join("|"));
/** LuaLaTeX needs seconds to prepare these fonts for their first use. What it makes is in packs of its own. */
const PREPARED = [
  "\\usepackage{kotex}",
  ...["TeX Gyre Termes", "TeX Gyre Pagella", "TeX Gyre Heros", "Libertinus Serif", "STIX Two Text"].map((family) => (
    `\\usepackage{fontspec}\\setmainfont{${family}}`
  ))
];
/** Packages whose fonts every document may use. */
const FONT_PACKAGES = "texlive-base texlive-latex-base texlive-latex-recommended texlive-fonts-recommended cm-super cm-super-minimal lmodern tex-gyre".split(" ");
/** Files next to packages that only other engines and programs read. */
const UNUSED = /\.(4ht|cmap|eps|ps|swf|mp4|gz|js|html|xml|xsl|csl|py|md|ltxml|bdf|cwl|svg|mkiv)$/i;
const TYPES = {
  tex: { test: (name) => !UNUSED.test(name) },
  fonts: /\.(tfm|vf|pfb|enc|map|otf|ttf|ttc|tec)$|glyphlist\.txt$/,
  bibtex: /\.(bst|bib|csf)$/,
  metapost: /\.(mp|mpxl)$/,
  // LuaTeX looks for modules there. Everything else is a program.
  scripts: /\.lua$/,
  metafont: /\.(mf|ini)$/,
  dvips: /\.(pro|enc|map|cfg|pfb)$|^config[^/]*$/
};
/** Where Debian keeps Perl modules, in the order of the search. */
const PERL_ROOTS = [
  /^\/usr\/lib\/[^/]+\/perl5\/[\d.]+\/(.+)/, /^\/usr\/share\/perl5\/(.+)/, /^\/usr\/lib\/[^/]+\/perl-base\/(.+)/,
  /^\/usr\/lib\/[^/]+\/perl\/[\d.]+\/(.+)/, /^\/usr\/share\/perl\/[\d.]+\/(.+)/
];
const PERL_FILES = /\.(pm|pl|al|ix|txt|conf|xml|allkeys)$|^unicore\/version$/;
/** Modules that build and test other modules, talk to other programs, or know places and languages for dates. */
const PERL_UNUSED = new RegExp(`^(${[
  "App", "Archive", "CORE", "CPAN", "Compress", "DBM_Filter", "DateTime/Locale/(?!Base|Catalog|Data|FromData|Util|en)",
  "DateTime/TimeZone/(Africa|America|Antarctica|Asia|Atlantic|Australia|Europe|Indian|Pacific)/", "Devel/PPPort",
  "ExtUtils", "HTTP/Tiny", "IO/Compress", "IO/Uncompress", "JSON", "Module/CoreList", "Net/",
  "Perl/OSType", "Pod/(?!Usage)", "TAP", "Test", "Thread", "autodie", "perl5db", "pod/"
].join("|")})|\\.pod$`);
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
    for (const kind of [
      "tex/latex", "tex/xelatex", "tex/lualatex", "tex/generic", "tex/xetex", "tex/luatex", "tex/plain", "bibtex",
      "dvips", "metafont", "metapost", "scripts"
    ]) {
      const directory = path.join(root, kind);
      if (!existsSync(directory)) {
        continue;
      }
      const types = TYPES[kind.split("/")[0]];
      for (const name of readdirSync(directory).sort()) {
        if (!statSync(path.join(directory, name)).isDirectory()) {
          continue;
        }
        if ((kind === "bibtex" && name === "bib") || (kind === "scripts" && LUA_PROGRAMS.has(name))) {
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
    for (const kind of ["tfm", "vf", "type1", "enc", "map", "opentype", "truetype", "misc/xetex"]) {
      const directory = path.join(root, "fonts", kind);
      if (!existsSync(directory)) {
        continue;
      }
      for (const [file, absolute, size] of walk(directory)) {
        const name = `fonts/${kind}/${file}`;
        if (!TYPES.fonts.test(file) || UNUSED_ENCODING.test(file)) {
          continue;
        }
        const parts = file.split("/");
        const family = parts[Math.min(1, parts.length - 2)] ?? "";
        const isCommon = common.has(name) || GREEK_FONTS.test(name);
        const outline = /^fonts\/(opentype|truetype)\//.test(name);
        const key = outline ? `${kind}/${family}` : family;
        fonts.push({ name, absolute, size, key, outline, isCommon: outline ? COMMON_OUTLINES.test(name) : isCommon });
        if (outline || !isCommon) {
          familySizes.set(key, (familySizes.get(key) ?? 0) + size);
        }
      }
    }
  }
  const left = new Set();
  for (const { name, absolute, size, key, outline, isCommon } of fonts) {
    const [limit, listed] = outline ? [LARGE_OUTLINES, LARGE_OUTLINE_FAMILIES] : [LARGE_FONTS, LARGE_FONT_FAMILIES];
    const reduced = !outline && REDUCED_FONT_FAMILIES.has(key) && !RARE_ENCODINGS.test(name) && !RARE_WEIGHTS.test(name);
    const small = familySizes.get(key) <= limit && !RARE_FONT_FAMILIES.has(key);
    if (isCommon || small || listed.has(key) || reduced) {
      offer(name, absolute, size);
    } else {
      left.add(key);
    }
  }
  for (const [family, sources] of metafontFamilies(fonts)) {
    if (sources.reduce((sum, { size }) => sum + size, 0) <= LARGE_SOURCES || WANTED_SOURCES.has(family)) {
      sources.forEach(({ name, absolute, size }) => offer(name, absolute, size));
    } else {
      left.add(family);
    }
  }
  console.log(`font families that were left out: ${[...left].join(", ")}`);
  console.log(`large packages that were left out: ${leftOut.join(", ")}`);
  return files;
}

/** The sources for Metafont in the directories that have a font without outlines. */
function metafontFamilies(fonts) {
  const stem = (name) => path.basename(name).replace(/\.\w+$/, "");
  const map = readFileSync(execFileSync("kpsewhich", ["pdftex.map"], { encoding: "utf8" }).trim(), "latin1");
  const drawn = new Set(map.match(/^[^%\s]\S*/gm));
  const metrics = new Set();
  for (const { name } of fonts) {
    (name.endsWith(".vf") ? drawn : metrics).add(stem(name));
  }
  const families = new Map();
  for (const root of roots.map((root) => path.join(root, "fonts/source")).filter((root) => existsSync(root))) {
    for (const [file, absolute, size] of walk(root)) {
      if (/\.(mf|cal|cmn|gen|mac|map|uni|xtr)$/.test(file)) {
        const directory = path.dirname(file);
        families.set(directory, [...(families.get(directory) ?? []), { name: `fonts/source/${file}`, absolute, size }]);
      }
    }
  }
  return Array.from(families, ([directory, sources]) => [path.basename(directory), sources]).filter(([family, sources]) => (
    WANTED_SOURCES.has(family) || sources.some(({ name }) => metrics.has(stem(name)) && !drawn.has(stem(name)))
  ));
}

let perlLicenses = "";
/** Biber and the Perl modules that it can load, as they are installed here, without their manuals. */
function perlModules() {
  const field = (line) => line.split("\t");
  const installed = new Map(execFileSync("dpkg-query", ["-W", "-f", "${Package}\t${Depends}\n"], {
    encoding: "utf8", maxBuffer: 1 << 26
  }).split("\n").map(field));
  // The compiled part of Encode is that of Perl itself, and the last ones fetch data from the network.
  const packages = new Set(["biber", "libencode-perl", "libwww-perl", "libio-socket-ssl-perl", "libnet-ssleay-perl"]);
  const wanted = ["biber"];
  for (const name of wanted) {
    for (const [, needed] of (installed.get(name) ?? "").matchAll(/(?:^|[,|]) *((?:lib)?perl[a-z0-9.-]*|lib[a-z0-9.+-]*-perl)\b/g)) {
      if (installed.has(needed) && !packages.has(needed)) {
        packages.add(needed);
        wanted.push(needed);
      }
    }
  }
  perlLicenses = wanted.map((name) => [name, `/usr/share/doc/${name}/copyright`]).filter(([, file]) => existsSync(file))
    .map(([name, file]) => `==== ${name} ====\n\n${readFileSync(file, "utf8")}\n`).join("\n");
  const listed = execFileSync("dpkg-query", ["-L", ...wanted], { encoding: "utf8", maxBuffer: 1 << 26 }).split("\n");
  const modules = new Map([["/perl/start.pl", readFileSync(path.join(settings, "biber/start.pl"))]]);
  const offer = (name, content) => {
    if (!modules.has(name)) {
      modules.set(name, withoutManual(content));
    }
  };
  offer("/perl/biber", readFileSync("/usr/bin/biber"));
  const tables = mkdtempSync(path.join(tmpdir(), "encodings-"));
  execFileSync("perl", [path.join(settings, "biber/tables.pl"), tables]);
  for (const [name, absolute] of walk(tables)) {
    modules.set(`/perl/lib/Encode/tables/${name}`, readFileSync(absolute));
  }
  rmSync(tables, { recursive: true });
  for (const directory of [path.join(settings, "biber/lib"), path.join(engine, "perl")]) {
    for (const [name, absolute] of walk(directory)) {
      offer(`/perl/lib/${name}`, readFileSync(absolute));
    }
  }
  for (const root of PERL_ROOTS) {
    for (const line of listed) {
      const [, name] = root.exec(line) ?? [];
      if (name && PERL_FILES.test(name) && !PERL_UNUSED.test(name) && statSync(line).isFile()) {
        offer(`/perl/lib/${name}`, readFileSync(line));
      }
    }
  }
  return modules;
}

function withoutManual(content) {
  const text = content.toString("latin1");
  const code = /^__DATA__$/m.test(text) ? text : text.replace(/^__END__\n[^]*/m, "__END__\n");
  return Buffer.from(code.replace(/^=[a-z][^]*?(?:^=cut\b.*\n|$(?![^]))/gim, "\n"), "latin1");
}

const files = collect();
const generated = new Map();
const generate = (name, content) => {
  const bytes = Buffer.from(content);
  generated.set(name, bytes);
  files.set(name, { size: bytes.length });
};
generate("/cnf/texmf.cnf", readFileSync(path.join(settings, "texmf.cnf")));
const MODULES = ["pdftex", "xetex", "xdvipdfmx", "luahbtex", "dvips", "mf", "gftopk", "bibtex", "biber", "gs"];
for (const name of MODULES.filter((name) => name !== "biber" && name !== "gs")) {
  generate(`/bin/${name}`, "");
}
generate("/texmf-var/latexd/pictures.tex", readFileSync(path.join(web, "../crates/tex-native-session/tex/pictures.tex")));
const configuration = execFileSync("kpsewhich", ["pdftexconfig.tex"], { encoding: "utf8" }).trim();
generate("/texmf-var/tex/generic/config/pdftexconfig.tex", readFileSync(configuration));
// The command that converts PostScript figures is the usual one.
const converter = readFileSync(execFileSync("kpsewhich", ["-progname=dvipdfmx", "-format=other text files", "dvipdfmx.cfg"], {
  encoding: "utf8"
}).trim(), "latin1").match(/^D .*\bgs .*$/m)[0];
generate("/texmf-var/dvipdfmx/dvipdfmx.cfg", `V 5\nz 1\nC 0x0020\nf pdftex.map\n${converter}\n`);
for (const [name, absolute, size] of walk(path.join(engine, "gs"))) {
  files.set(`/gs/${name}`, { absolute, size });
}
// Which languages are hyphenated, and with which files.
for (const name of ["language.dat", "language.def", "language.dat.lua"]) {
  const absolute = execFileSync("kpsewhich", [name], { encoding: "utf8" }).trim();
  files.set(`/texmf-var/tex/generic/config/${name}`, { absolute, size: statSync(absolute).size });
}
for (const [name, absolute, size] of walk(path.join(engine, "icu"))) {
  files.set(`/icu/${name}`, { absolute, size });
}
for (const [name, content] of perlModules()) {
  generate(name, content);
}
const available = new Set(Array.from(files.keys(), (name) => name.slice(name.lastIndexOf("/") + 1)));
for (const name of ["pdftex.map", "psfonts.map"]) {
  const map = readFileSync(execFileSync("kpsewhich", [name], { encoding: "utf8" }).trim(), "latin1");
  generate(`/texmf-var/fonts/map/${name}`, map.split("\n").filter((line) => {
    const font = /<<?([^\s<]+\.pf[ab])/.exec(line);
    return font && available.has(font[1]);
  }).join("\n").concat("\n"));
}

// XeTeX finds fonts by their names in this list. Fields of the same kind end with the byte 31.
const outlines = [...files.keys()].filter((name) => /^\/texmf\/fonts\/.*\.(otf|ttf|ttc)$/.test(name)).sort();
const names = new Map(outlines.map((name) => [files.get(name).absolute, name]));
const FIELDS = ["family", "style", "fullname"].map((name) => `%{[]${name}{%{${name}}\x1f}}`);
generate("/texmf/fonts.txt", execFileSync("fc-scan", [
  "--format", `%{file}\t%{index}\t%{weight}\t%{width}\t%{slant}\t${FIELDS.join("\t")}%{postscriptname}\x1f\n`,
  ...names.keys()
], { encoding: "utf8", maxBuffer: 1 << 28 }).split("\n").flatMap((line) => {
  const [file, ...fields] = line.split("\t");
  // A font with variations is also listed as each of its instances, under a number from 65536 on.
  return names.has(file) && Number(fields[0]) < 65536 ? [[names.get(file), ...fields].join("\t")] : [];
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
  // The index of the fonts for LuaTeX is made by looking through all folders.
  list: (name) => [...files.keys(), ...directories].filter((file) => path.dirname(file) === name).map((file) => path.basename(file)),
  read(name) {
    if (listings.has(name)) {
      return listings.get(name);
    }
    used.add(name);
    return generated.get(name) ?? readFileSync(files.get(name).absolute);
  }
};
const environment = {
  TEXMFCNF: "/cnf", HOME: PROJECT, SELFAUTOLOC: "/bin", SELFAUTODIR: "/", SELFAUTOPARENT: "/", PATH: "/bin",
  ICU_DATA: "/icu"
};
const compiled = new Map();
const module = (name) => {
  const found = compiled.get(name) ?? new WebAssembly.Module(readFileSync(path.join(engine, `${name}.wasm`)));
  compiled.set(name, found);
  return found;
};

for (const [program, recipe] of Object.entries(PROGRAMS)) {
  console.log(`generating the format of ${recipe.title}`);
  const format = runTex(module(recipe.engine), library, {
    arguments: [
      `/bin/${recipe.engine}`, "-ini", ...(program === "lualatex" ? [] : ["-etex"]), `-jobname=${program}`,
      `-progname=${program}`, "-interaction=nonstopmode", `${program === "lualatex" ? "" : "*"}${program}.ini`
    ],
    environment, inputs: new Map(), now: Date.now()
  });
  const dumped = format.outputs.get(`${PROJECT}/${program}.fmt`);
  if (format.exitCode !== 0 || !dumped) {
    const errors = format.terminal.match(/^!.*$/gm) ?? [format.terminal.slice(-2000)];
    throw new Error(`cannot generate the format:\n${errors.join("\n")}`);
  }
  generate(`/texmf-var/web2c/${program}.fmt`, dumped);
}
const base = runTex(module("mf"), library, {
  arguments: ["/bin/mf", "-ini", "-progname=mf", "-interaction=nonstopmode", "mf.ini"], environment, inputs: new Map(), now: Date.now()
});
if (base.exitCode !== 0) {
  throw new Error(`cannot prepare Metafont:\n${base.terminal.slice(-2000)}`);
}
generate("/texmf-var/web2c/mf.base", base.outputs.get(`${PROJECT}/mf.base`));
refresh();

/** Builds documents, and returns what LuaTeX has written about their fonts. */
async function build(program, samples) {
  const learned = new Map();
  for (const sample of samples) {
    const engine = new TexEngine({ module, library, environment });
    const build = await engine.build(sample, "main.tex", { program });
    const errors = build.messages.filter(({ severity }) => severity === "error");
    if (!build.pdf || errors.length) {
      throw new Error(`cannot build a sample with ${program}: ${JSON.stringify(errors)}\n${build.log.slice(-2000)}`);
    }
    for (const [name, bytes] of engine.cache) {
      if (/\.luc(\.gz)?$/.test(name) && !name.includes("lookup-cache")) {
        learned.set(name, bytes);
      }
    }
  }
  return learned;
}

console.log("listing the fonts for LuaLaTeX");
const learn = (learned) => {
  for (const [name, bytes] of learned) {
    generate(name, bytes);
  }
  refresh();
};
learn(await build("lualatex", [{
  "main.tex": Buffer.from("\\documentclass{article}\\begin{document}\\font\\x={name:Latin Modern Roman}\\x x\\end{document}")
}]));
// The browser would have to fetch all fonts to make the index again.
generate("/texmf-var/tex/luatex/luaotfload.conf", "[db]\n  update-live = false\n");
refresh();
console.log("preparing fonts for LuaLaTeX");
learn(await build("lualatex", PREPARED.map((preamble) => ({
  "main.tex": Buffer.from([
    `\\documentclass{article}${preamble}\\begin{document}`,
    ...["\\rmfamily", "\\sffamily"].map((family) => `${family} a\\textbf{b}\\textit{c}\\textbf{\\textit{d}} 가\\textbf{나}`),
    "\\end{document}"
  ].join("\n"))
}))));

// Documents with BibLaTeX start with these parts of Biber.
used.clear();
await build("pdflatex", [{
  "main.tex": readFileSync(path.join(settings, "biber/common.tex")), "common.bib": readFileSync(path.join(settings, "biber/common.bib"))
}]);
const perlUsed = new Set([...used].filter((name) => name.startsWith("/perl/")));

// And these are the parts of Ghostscript for most figures and for the output of dvips.
used.clear();
for (const program of Object.keys(PROGRAMS)) {
  await build(program, [{
    "main.tex": Buffer.from(
      "\\documentclass{article}\\usepackage{graphicx}\\begin{document}\\includegraphics{common.eps}\\end{document}"
    ),
    "common.eps": readFileSync(path.join(settings, "ghostscript/common.eps"))
  }]);
}
const gsUsed = new Set([...used].filter((name) => name.startsWith("/gs/")));

const example = path.join(web, "apps/viewer/src/lib/tex/example");
const exampleFiles = Object.fromEntries(readdirSync(example).map((name) => [name, readFileSync(path.join(example, name))]));
/** The programs that need a file for these documents. It is loaded at the start, everything else on demand. */
const users = new Map();
for (const [program, { engine }] of Object.entries(PROGRAMS)) {
  const samples = [
    exampleFiles, { "main.tex": readFileSync(path.join(settings, engine === "pdftex" ? "common.tex" : "common-unicode.tex")) }
  ];
  if (program === "lualatex") {
    learn(await build(program, samples));
  }
  used.clear();
  await build(program, samples);
  for (const name of used) {
    if (!name.startsWith("/gs/")) {
      users.set(name, [...(users.get(name) ?? []), program]);
    }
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
const packs = [];
const addPack = (label, names) => packs.push({ label, names });
const cores = Object.fromEntries(Object.keys(PROGRAMS).map((program) => [program, []]));
for (const programs of new Set(Array.from(users.values(), String))) {
  for (const program of programs.split(",")) {
    cores[program].push(packs.length);
  }
  addPack(`core-${programs.replaceAll(",", "-")}`, [...files.keys()].filter((name) => String(users.get(name)) === programs).sort(byDirectory));
}
cores.biber = [packs.length];
addPack("core-biber", [...perlUsed].sort(byDirectory));
cores.gs = [packs.length];
addPack("core-gs", [...gsUsed].sort(byDirectory));
const groups = new Map();
for (const name of [...files.keys()].filter((name) => (
  !users.has(name) && !perlUsed.has(name) && !gsUsed.has(name)
)).sort(byDirectory)) {
  // The package that a file belongs to, such as `tex/latex/siunitx`.
  const parts = name.split("/").slice(2);
  const key = /^\/(icu|perl|gs)\//.test(name) ? name.split("/")[1] : parts.slice(0, parts[0] === "fonts" ? 4 : 3).join("-");
  groups.set(key, [...(groups.get(key) ?? []), name]);
}
for (const [key, names] of groups) {
  const limit = /^fonts-(type1|opentype|truetype)/.test(key) ? FONT_PACK_BYTES : PACK_BYTES;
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
// GitHub allows a site only 1 GB, and servers do not compress every kind of file. So the page inflates the packs.
const compress = promisify(deflateRaw);
const written = [];
const writePacks = async (waiting) => {
  for (const [index, { label, names }] of waiting) {
    const directories = [];
    for (const name of names) {
      if (directories.at(-1)?.[0] !== path.dirname(name)) {
        directories.push([path.dirname(name), []]);
      }
      directories.at(-1)[1].push(path.basename(name), files.get(name).size);
    }
    const bytes = await compress(Buffer.concat(names.map(contents)), { level: 9 });
    written[index] = { name: publish(label, "pack", bytes), size: bytes.length, directories };
  }
};
const waiting = packs.entries();
await Promise.all(Array.from({ length: 4 }, () => writePacks(waiting)));
const modules = Object.fromEntries(MODULES.map((name) => {
  const bytes = readFileSync(path.join(engine, `${name}.wasm`));
  return [name, { name: publish(name, "wasm", bytes), size: bytes.length }];
}));
writeFileSync(path.join(output, "index.json"), JSON.stringify({ modules, environment: { ...environment, LATEXD_NAMES: NAMES, LATEXD_MAP: FONTS }, cores, packs: written }));
// For the daemon, which looks for engines under these names.
mkdirSync(path.join(output, "engines"));
for (const name of readdirSync(path.join(engine, "daemon"))) {
  writeFileSync(path.join(output, "engines", name), readFileSync(path.join(engine, "daemon", name)));
}
writeFileSync(path.join(output, "README.txt"), readFileSync(path.join(settings, "NOTICE.txt")));
writeFileSync(path.join(output, "perl-copyright.txt"), perlLicenses);
writeFileSync(path.join(output, "ghostscript-copying.txt"), readFileSync(path.join(engine, "gs/COPYING")));
const total = written.reduce((sum, pack) => sum + pack.size, 0);
console.log(`${files.size} files in ${written.length} packs, ${(total / 1e6).toFixed(1)} MB`);
for (const [program, core] of Object.entries(cores)) {
  const { engine: name, title } = PROGRAMS[program] ?? { engine: program, title: program === "gs" ? "Ghostscript" : "Biber" };
  const size = core.reduce((sum, pack) => sum + written[pack].size, modules[name].size);
  console.log(`${title} starts with ${(size / 1e6).toFixed(1)} MB`);
}
