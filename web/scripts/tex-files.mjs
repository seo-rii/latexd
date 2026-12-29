// Selects, packs and indexes TeX files for the browser engine. The layout of the
// index is described in apps/viewer/src/lib/tex-files.ts, which reads it.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, realpath, rename, rm, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { promisify } from "node:util";
import { constants, gzipSync } from "node:zlib";

export const INDEX_VERSION = 1;

// Enough for articles and slides with the packages of the LaTeX team and the most common
// others. Fonts are Computer Modern in the old and the new encoding, Latin Modern and the
// 35 standard ones. A star at the end of an entry stands for any rest of a name.
export const DEFAULT_DIRECTORIES = [
  "tex/generic/atbegshi", "tex/generic/babel", "tex/generic/babel-english",
  "tex/generic/bigintcalc", "tex/generic/bitset", "tex/generic/config",
  "tex/generic/etexcmds", "tex/generic/gettitlestring", "tex/generic/hyph-utf8",
  "tex/generic/hyphen", "tex/generic/iftex", "tex/generic/infwarerr", "tex/generic/intcalc",
  "tex/generic/kvdefinekeys", "tex/generic/ltxcmds", "tex/generic/pdfescape",
  "tex/generic/pdftexcmds", "tex/generic/pgf", "tex/generic/soul", "tex/generic/stringenc",
  "tex/generic/tex-ini-files", "tex/generic/tracklang", "tex/generic/ulem", "tex/generic/uniquecounter",
  "tex/generic/xkeyval", "tex/generic/xstring", "tex/latex/abstract", "tex/latex/adjustbox",
  "tex/latex/algorithm2e", "tex/latex/algorithmicx", "tex/latex/algorithms",
  "tex/latex/amscls", "tex/latex/amsfonts", "tex/latex/amsmath", "tex/latex/appendix",
  "tex/latex/atveryend", "tex/latex/auxhook", "tex/latex/base", "tex/latex/beamer", "tex/latex/biblatex",
  "tex/latex/booktabs", "tex/latex/cancel", "tex/latex/caption", "tex/latex/cite",
  "tex/latex/cleveref", "tex/latex/collectbox", "tex/latex/colortbl", "tex/latex/comment",
  "tex/latex/csquotes", "tex/latex/datatool", "tex/latex/diagbox", "tex/latex/elsarticle", "tex/latex/enumitem",
  "tex/latex/environ", "tex/latex/epstopdf-pkg", "tex/latex/eso-pic", "tex/latex/etoolbox",
  "tex/latex/fancyhdr", "tex/latex/float", "tex/latex/footmisc", "tex/latex/geometry",
  "tex/latex/glossaries", "tex/latex/graphics", "tex/latex/graphics-cfg", "tex/latex/graphics-def",
  "tex/latex/hopatch", "tex/latex/hycolor", "tex/latex/hyperref", "tex/latex/ieeetran",
  "tex/latex/imakeidx", "tex/latex/jknapltx", "tex/latex/koma-script",
  "tex/latex/kvoptions", "tex/latex/kvsetkeys", "tex/latex/l3backend",
  "tex/latex/l3kernel", "tex/latex/l3packages", "tex/latex/letltxmacro", "tex/latex/lineno", "tex/latex/logreq",
  "tex/latex/listings", "tex/latex/llncs", "tex/latex/lm", "tex/latex/makecell",
  "tex/latex/mathtools", "tex/latex/mdwtools", "tex/latex/mfirstuc", "tex/latex/microtype", "tex/latex/multirow",
  "tex/latex/natbib", "tex/latex/nomencl", "tex/latex/oberdiek", "tex/latex/parskip", "tex/latex/pdflscape",
  "tex/latex/pgf", "tex/latex/placeins", "tex/latex/preprint", "tex/latex/psnfss",
  "tex/latex/ragged2e", "tex/latex/refcount", "tex/latex/rerunfilecheck",
  "tex/latex/setspace", "tex/latex/siunitx", "tex/latex/stmaryrd", "tex/latex/subfig",
  "tex/latex/supertabular", "tex/latex/tcolorbox", "tex/latex/threeparttable", "tex/latex/titlesec",
  "tex/latex/todonotes", "tex/latex/tools", "tex/latex/tracklang", "tex/latex/translator", "tex/latex/trimspaces",
  "tex/latex/units", "tex/latex/url", "tex/latex/varwidth", "tex/latex/wrapfig",
  "tex/latex/xcolor", "tex/latex/xfor", "tex/latex/xkeyval", "tex/latex/xurl", "tex/plain/base",
  "fonts/map/pdftex/updmap", "fonts/enc/dvips/base", "fonts/enc/dvips/cm-super",
  "fonts/enc/dvips/lm", "fonts/tfm/adobe/courier", "fonts/tfm/adobe/helvetic",
  "fonts/tfm/adobe/palatino", "fonts/tfm/adobe/symbol", "fonts/tfm/adobe/times",
  "fonts/tfm/adobe/zapfding", "fonts/tfm/jknappen/ec", "fonts/tfm/public/amsfonts",
  "fonts/tfm/public/cm", "fonts/tfm/public/latex-fonts", "fonts/tfm/public/lm",
  "fonts/tfm/public/rsfs", "fonts/tfm/public/stmaryrd", "fonts/vf/adobe/courier",
  "fonts/vf/adobe/helvetic", "fonts/vf/adobe/palatino", "fonts/vf/adobe/times",
  "fonts/type1/public/amsfonts", "fonts/type1/public/cm-super/sfbi*",
  "fonts/type1/public/cm-super/sfbx*", "fonts/type1/public/cm-super/sfcc*",
  "fonts/type1/public/cm-super/sfrm*", "fonts/type1/public/cm-super/sfsl*",
  "fonts/type1/public/cm-super/sfss*", "fonts/type1/public/cm-super/sfsx*",
  "fonts/type1/public/cm-super/sfti*", "fonts/type1/public/cm-super/sftt*",
  "fonts/type1/public/lm", "fonts/type1/public/rsfs", "fonts/type1/public/stmaryrd",
  "fonts/type1/urw/courier", "fonts/type1/urw/helvetic", "fonts/type1/urw/palatino",
  "fonts/type1/urw/symbol", "fonts/type1/urw/times", "fonts/type1/urw/zapfding",
  "bibtex/bib/ieeetran", "bibtex/bst/amscls", "bibtex/bst/base", "bibtex/bst/elsarticle",
  "bibtex/bst/ieeetran", "bibtex/bst/llncs", "bibtex/bst/natbib",
  "makeindex/base", "makeindex/latex", "makeindex/nomencl"
];

// What `writeTexFiles` makes, finished or not.
const PACKED_FILE = /^[0-9a-f]{32}\.bin(\.part)?$/;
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
  const prefixes = directories.map((entry) => entry.endsWith("*")
    ? entry.slice(0, -1)
    : entry.replace(/\/*$/, "/"));
  const trees = new Map();
  // A printer's cache may contain logs and other files alongside the fonts.
  // The engine asks for the exact resolution, as in cmtt10.600pk.
  const files = listing.files.filter(([kind, name]) => isTreeName(name) && (kind !== "pk"
    || (name.startsWith("fonts/pk/") && /^.+\.[1-9][0-9]*(?:pk|gf)$/.test(path.posix.basename(name)))));
  for (const [, name, file] of files) {
    const tree = file.slice(0, -name.length);
    if (!trees.has(tree)) trees.set(tree, await realpath(tree));
  }
  const selected = [];
  let outside = 0;
  const seen = new Set();
  for (const [kind, name, file] of files) {
    const wanted = asked.has(file)
      || (!onlyAsked && prefixes.some((prefix) => name.startsWith(prefix)));
    // The first tree wins for equal names.
    if (!wanted || seen.has(`${kind}/${name}`)) continue;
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

/**
 * Rasterize only fonts named explicitly by the person building the bundle.
 * A document cannot start an external program or supply METAFONT commands.
 * The viewer turns each GF into PK on first use.
 */
export async function addMetafonts(work, selected, requests, run = promisify(execFile)) {
  const present = new Set(selected.map(({ name }) => path.posix.basename(name)));
  for (const request of new Set(requests)) {
    const match = /^([a-zA-Z][a-zA-Z0-9]{0,62})\.([1-9][0-9]{1,3})$/.exec(request);
    if (!match || Number(match[2]) < 72 || Number(match[2]) > 2400) {
      throw new Error("Expected --metafont NAME.DPI with an alphanumeric font name and 72 to 2400 dpi");
    }
    const [, name, dpi] = match;
    const gf = `${request}gf`;
    const haveBitmap = present.has(gf) || present.has(`${request}pk`);
    if (haveBitmap && present.has(`${name}.tfm`)) continue;
    const cwd = path.join(work, request);
    await mkdir(cwd);
    await run("mf", [
      "-interaction=nonstopmode", "-halt-on-error",
      `\\mode:=ljfour; mag:=${dpi}/600; nonstopmode; input ${name}.mf`
    ], {
      cwd, timeout: 60_000, windowsHide: true,
      env: {
        ...process.env, MKTEXMF: "0", openin_any: "p", openout_any: "p",
        SOURCE_DATE_EPOCH: process.env.SOURCE_DATE_EPOCH ?? "946684800", FORCE_SOURCE_DATE: "1"
      }
    });
    for (const [kind, file] of [["pk", gf], ["tfm", `${name}.tfm`]]) {
      if (present.has(file) || (kind === "pk" && haveBitmap)) continue;
      const source = path.join(cwd, file);
      const size = (await stat(source)).size;
      if (!size || size > 4 * 1024 * 1024) throw new Error(`Invalid size for ${file}`);
      selected.push({ kind, name: `fonts/${kind}/metafont/${file}`, path: source, asked: false });
      present.add(file);
    }
  }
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
    // An interrupted run must not leave a file that looks complete.
    await writeFile(`${target}.part`, packed);
    await rename(`${target}.part`, target);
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
    if (!used.has(file) && PACKED_FILE.test(file)) await rm(path.join(directory, file));
  }
  return { sizes, prefetch: { files: prefetch.size, packed: cold } };
}
