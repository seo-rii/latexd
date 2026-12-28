// Selects, packs and indexes TeX files for the browser engine. The layout of the
// index is described in apps/viewer/src/lib/tex-files.ts, which reads it.
import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { constants, gzipSync } from "node:zlib";

export const INDEX_VERSION = 1;

// Enough for articles with the packages of the LaTeX team and the most common others.
// Fonts are Computer Modern and the 35 standard ones.
export const DEFAULT_DIRECTORIES = [
  "tex/generic/atbegshi", "tex/generic/babel", "tex/generic/babel-english",
  "tex/generic/bitset", "tex/generic/config", "tex/generic/epstopdf-pkg",
  "tex/generic/etexcmds", "tex/generic/gettitlestring", "tex/generic/hyph-utf8",
  "tex/generic/hyphen", "tex/generic/iftex", "tex/generic/infwarerr",
  "tex/generic/intcalc", "tex/generic/kvdefinekeys", "tex/generic/kvsetkeys",
  "tex/generic/l3backend", "tex/generic/ltxcmds", "tex/generic/pdfescape",
  "tex/generic/pdftexcmds", "tex/generic/pgf", "tex/generic/stringenc",
  "tex/generic/tex-ini-files", "tex/generic/uniquecounter", "tex/generic/xkeyval",
  "tex/latex/algorithmicx", "tex/latex/algorithms", "tex/latex/amscls",
  "tex/latex/amsfonts", "tex/latex/amsmath", "tex/latex/appendix",
  "tex/latex/atveryend", "tex/latex/auxhook", "tex/latex/base", "tex/latex/bigintcalc",
  "tex/latex/bitset", "tex/latex/booktabs", "tex/latex/caption", "tex/latex/cite",
  "tex/latex/cleveref", "tex/latex/enumitem", "tex/latex/epstopdf-pkg",
  "tex/latex/etoolbox", "tex/latex/fancyhdr", "tex/latex/float", "tex/latex/geometry",
  "tex/latex/graphics", "tex/latex/graphics-cfg", "tex/latex/graphics-def",
  "tex/latex/hopatch", "tex/latex/hycolor", "tex/latex/hyperref", "tex/latex/jknappen",
  "tex/latex/kvoptions", "tex/latex/l3backend", "tex/latex/l3kernel",
  "tex/latex/l3packages", "tex/latex/letltxmacro", "tex/latex/listings",
  "tex/latex/mathtools", "tex/latex/mdwtools", "tex/latex/microtype",
  "tex/latex/multirow", "tex/latex/natbib", "tex/latex/oberdiek", "tex/latex/parskip",
  "tex/latex/pgf", "tex/latex/psnfss", "tex/latex/refcount", "tex/latex/rerunfilecheck",
  "tex/latex/stringenc", "tex/latex/subcaption", "tex/latex/subfig",
  "tex/latex/titlesec", "tex/latex/tools", "tex/latex/translator", "tex/latex/units",
  "tex/latex/url", "tex/latex/wrapfig", "tex/latex/xcolor", "tex/latex/xkeyval",
  "tex/latex/xstring", "tex/plain/base",
  "fonts/map/pdftex/updmap", "fonts/enc/dvips/base", "fonts/enc/dvips/cm-super",
  "fonts/enc/pdftex/base",
  "fonts/tfm/public/amsfonts", "fonts/tfm/public/cm", "fonts/tfm/public/latex-fonts",
  "fonts/tfm/jknappen/ec", "fonts/tfm/jknappen/tc", "fonts/tfm/ptmr8t",
  "fonts/tfm/adobe/courier", "fonts/tfm/adobe/helvetic", "fonts/tfm/adobe/palatino",
  "fonts/tfm/adobe/symbol", "fonts/tfm/adobe/times", "fonts/tfm/adobe/zapfding",
  "fonts/vf/adobe/courier", "fonts/vf/adobe/helvetic", "fonts/vf/adobe/palatino",
  "fonts/vf/adobe/times",
  "fonts/type1/public/amsfonts", "fonts/type1/urw/courier", "fonts/type1/urw/helvetic",
  "fonts/type1/urw/palatino", "fonts/type1/urw/symbol", "fonts/type1/urw/times",
  "fonts/type1/urw/zapfding"
];

const NAME = /^[^\0-\x1f\\]+$/;

/** A name inside of a tree that can not lead out of it. */
export function isTreeName(name) {
  return NAME.test(name) && !name.startsWith("/")
    && name.split("/").every((part) => part && part !== "." && part !== "..");
}

function isBelow(directory, file) {
  const relative = path.relative(directory, file);
  return relative !== "" && !relative.startsWith("..") && !path.isAbsolute(relative);
}

/**
 * The listed files that are wanted, in the order of the listing. A file whose real
 * place is outside of all trees is left out, whatever link leads to it.
 */
export async function selectFiles(listing, { directories = [], onlyAsked = false } = {}) {
  const asked = new Set(listing.asked);
  const prefixes = directories.map((directory) => directory.replace(/\/*$/, "/"));
  const trees = new Map();
  for (const [, name, file] of listing.files) {
    const tree = file.slice(0, -name.length);
    if (!trees.has(tree)) trees.set(tree, await realpath(tree));
  }
  const selected = [];
  let outside = 0;
  const seen = new Set();
  for (const [kind, name, file] of listing.files) {
    const wanted = asked.has(file)
      || (!onlyAsked && prefixes.some((prefix) => name.startsWith(prefix)));
    // The first tree wins for equal names.
    if (!wanted || !isTreeName(name) || seen.has(`${kind}/${name}`)) continue;
    seen.add(`${kind}/${name}`);
    const real = await realpath(file).catch(() => null);
    if (!real) continue;
    if (![...trees.values()].some((tree) => isBelow(tree, real))) {
      outside++;
      continue;
    }
    if ((await stat(real)).isFile()) {
      selected.push({ kind, name, path: real, asked: asked.has(file) });
    }
  }
  return { selected, outside };
}

/** The entries of a font map for fonts that are there. `pdftex.map` has 5 MB. */
export function reduceFontMap(data, metrics) {
  const lines = data.toString("latin1").split("\n");
  const kept = lines.filter((line) => metrics.has(line.trimStart().split(/\s/, 1)[0]));
  return Buffer.from(kept.join("\n") + "\n", "latin1");
}

const digestOf = (data) => createHash("sha256").update(data).digest("hex").slice(0, 32);

/** Writes the packed files, the format and `index.json`; returns the numbers of bytes. */
export async function writeTexFiles(out, { selected, format, formatKey }) {
  const directory = path.join(out, "files");
  await mkdir(directory, { recursive: true });
  const present = new Set(await readdir(directory));
  const used = new Set();
  const store = async (data) => {
    const digest = digestOf(data);
    const file = `${digest}.bin`;
    if (used.has(file)) return { digest, packed: 0 };
    used.add(file);
    const target = path.join(directory, file);
    if (present.has(file)) return { digest, packed: (await stat(target)).size };
    const packed = gzipSync(data, { level: constants.Z_BEST_COMPRESSION });
    await writeFile(target, packed);
    return { digest, packed: packed.byteLength };
  };

  const metrics = new Set(selected.filter((file) => file.kind === "tfm")
    .map((file) => path.basename(file.name, ".tfm")));
  const dirs = [];
  const files = {};
  const prefetch = new Set();
  const sizes = {};
  const count = (key, plain, packed) => {
    const size = sizes[key] ??= { files: 0, bytes: 0, packed: 0 };
    size.files++;
    size.bytes += plain;
    size.packed += packed;
  };
  for (const { kind, name, path: source, asked } of selected) {
    let data = await readFile(source);
    if (kind === "map") data = reduceFontMap(data, metrics);
    const { digest, packed } = await store(data);
    const dir = path.dirname(name);
    let at = dirs.indexOf(dir);
    if (at < 0) at = dirs.push(dir) - 1;
    // Names of files are data, and `__proto__` would be one.
    const names = files[kind] ??= Object.create(null);
    const base = path.basename(name);
    if (!Object.hasOwn(names, base)) names[base] = [];
    names[base].push(at, digest);
    count(kind, data.byteLength, packed);
    if (asked) prefetch.add(digest);
  }
  const { digest, packed } = await store(format);
  count("format", format.byteLength, packed);
  const index = {
    version: INDEX_VERSION,
    format_key: formatKey,
    format: digest,
    dirs,
    files,
    prefetch: [...prefetch]
  };
  const text = JSON.stringify(index);
  await writeFile(path.join(out, "index.json"), text);
  count("index", text.length, gzipSync(text).byteLength);
  let cold = 0;
  for (const digest of prefetch) cold += (await stat(path.join(directory, `${digest}.bin`))).size;
  for (const file of present) {
    if (!used.has(file)) await rm(path.join(directory, file), { recursive: true });
  }
  return { sizes, prefetch: { files: prefetch.size, packed: cold } };
}
