// Builds the TeX files of the browser engine from the local TeX installation.
//
//   node scripts/build-tex-files.mjs [--add DIRECTORY]... [--document FILE]...
//     [--only-documents] [--tree DIRECTORY]... [--metafont NAME.DPI]... [--out DIRECTORY] [--tool FILE]
//
// The result is for local use: it is git-ignored and must not be committed.
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { DEFAULT_DIRECTORIES, addMetafonts, selectFiles, writeTexFiles } from "./tex-files.mjs";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(webRoot, "..");
const sample = path.join(webRoot, "scripts/tex-files-sample.tex");

const { values } = parseArgs({
  options: {
    add: { type: "string", multiple: true, default: [] },
    metafont: { type: "string", multiple: true, default: [] },
    document: { type: "string", multiple: true, default: [] },
    "only-documents": { type: "boolean", default: false },
    tree: { type: "string", multiple: true, default: [] },
    out: { type: "string", default: path.join(webRoot, "apps/viewer/static/texmf") },
    tool: { type: "string" }
  }
});

function run(command, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { stdio: "inherit" });
    child.on("error", reject);
    child.on("exit", (code) => code === 0
      ? resolve()
      : reject(new Error(`${path.basename(command)} exited with ${code}`)));
  });
}

async function buildTool() {
  await run("cargo", [
    "build", "--locked", "--release",
    "--manifest-path", path.join(repoRoot, "Cargo.toml"),
    "--package", "tex-engine-wasi", "--bin", "tex-files"
  ]);
  const target = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(repoRoot, "target");
  return path.join(target, "release", process.platform === "win32" ? "tex-files.exe" : "tex-files");
}

const tool = values.tool ? path.resolve(values.tool) : await buildTool();
const work = await mkdtemp(path.join(tmpdir(), "latexd-tex-files-"));
try {
  await run(tool, [
    "--out", work,
    ...values.tree.flatMap((tree) => ["--tree", path.resolve(tree)]),
    ...[sample, ...values.document].flatMap((file) => ["--document", path.resolve(file)])
  ]);
  const listing = JSON.parse(await readFile(path.join(work, "files.json"), "utf8"));
  const { selected, outside } = await selectFiles(listing, {
    directories: [...DEFAULT_DIRECTORIES, ...values.add],
    onlyAsked: values["only-documents"]
  });
  await addMetafonts(work, selected, values.metafont);
  const out = path.resolve(values.out);
  await mkdir(out, { recursive: true });
  const { sizes, prefetch } = await writeTexFiles(out, {
    selected,
    format: await readFile(path.join(work, "latex.fmt")),
    formatKey: listing.format_key
  });
  console.table(sizes);
  console.log(`first compile: ${prefetch.files} files, ${prefetch.packed} compressed bytes`);
  if (outside) console.log(`left out ${outside} files that are links out of the TeX trees`);
  console.log(`wrote ${path.relative(process.cwd(), out) || "."}`);
} finally {
  await rm(work, { recursive: true, force: true });
}
