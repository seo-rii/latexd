import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { gunzipSync } from "node:zlib";
import {
  DEFAULT_DIRECTORIES, addMetafonts, isTreeName, reduceFontMap, selectFiles, writeTexFiles
} from "./tex-files.mjs";

async function inTemporaryDirectory(work) {
  const root = await mkdtemp(path.join(tmpdir(), "latexd-tex-files-test-"));
  try {
    await work(root);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

async function makeTree(root, files) {
  for (const [name, text] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(root, name)), { recursive: true });
    await writeFile(path.join(root, name), text);
  }
}

const listed = (tree, kind, name) => [kind, name, path.join(tree, name)];

test("names can not lead out of a tree", () => {
  for (const name of ["tex/latex/base/article.cls", "a", "a b/c..d", "x/.hidden"]) {
    assert.equal(isTreeName(name), true, name);
  }
  for (const name of ["", "/etc/passwd", "../a", "a/../b", "a//b", "a/", "./a", "a\\b", "a\nb", "a\0"]) {
    assert.equal(isTreeName(name), false, JSON.stringify(name));
  }
  for (const entry of DEFAULT_DIRECTORIES) assert.equal(isTreeName(entry), true, entry);
});

test("files are selected by directory, by prefix and by what documents asked for", () =>
  inTemporaryDirectory(async (root) => {
    const tree = path.join(root, "tree");
    const names = ["tex/a/a.sty", "tex/ab/b.sty", "tex/c/c.sty", "fonts/cm/sfrm10.pfb", "fonts/cm/sfxx10.pfb"];
    await makeTree(tree, Object.fromEntries(names.map((name) => [name, name])));
    const listing = {
      files: names.map((name) => listed(tree, name.startsWith("tex") ? "tex" : "type1", name)),
      asked: [path.join(tree, "tex/c/c.sty")]
    };
    const chosen = async (options) =>
      (await selectFiles(listing, options)).selected.map(({ name, asked }) => [name, asked]);
    assert.deepEqual(await chosen({ directories: ["tex/a", "fonts/cm/sfrm*"] }), [
      ["tex/a/a.sty", false], ["tex/c/c.sty", true], ["fonts/cm/sfrm10.pfb", false]
    ]);
    assert.deepEqual(await chosen({ directories: ["tex/a"], onlyAsked: true }), [["tex/c/c.sty", true]]);
  }));

test("the first tree wins, and links out of the trees are left out", () =>
  inTemporaryDirectory(async (root) => {
    const [first, second] = [path.join(root, "first"), path.join(root, "second")];
    await makeTree(first, { "tex/a.sty": "first" });
    await makeTree(second, { "tex/a.sty": "second", "tex/b.sty": "b" });
    await makeTree(root, { "private.txt": "private" });
    await symlink(path.join(root, "private.txt"), path.join(second, "tex/secret.sty"));
    await symlink(path.join(first, "tex/a.sty"), path.join(second, "tex/linked.sty"));
    await symlink(path.join(root, "nothing"), path.join(second, "tex/broken.sty"));
    const { selected, outside } = await selectFiles({
      files: [
        listed(first, "tex", "tex/a.sty"), listed(second, "tex", "tex/a.sty"),
        ...["b", "secret", "linked", "broken"].map((name) => listed(second, "tex", `tex/${name}.sty`)),
        ["tex", "../private.txt", path.join(second, "../private.txt")]
      ],
      asked: []
    }, { directories: ["tex", ".."] });
    assert.equal(outside, 1);
    assert.deepEqual(selected.map(({ name }) => name), ["tex/a.sty", "tex/b.sty", "tex/linked.sty"]);
    assert.equal(await readFile(selected[0].path, "utf8"), "first");
  }));

test("font maps keep the fonts that are there", () => {
  const map = Buffer.from("cmr10 CMR10 <cmr10.pfb\n% comment\n missing X <x.pfb\nptmr8r Times <8r.enc <u.pfb\n");
  assert.equal(
    reduceFontMap(map, new Set(["cmr10", "ptmr8r"])).toString(),
    "cmr10 CMR10 <cmr10.pfb\nptmr8r Times <8r.enc <u.pfb\n"
  );
});

test("only requested or explicitly selected PK and GF resolutions are packed", () =>
  inTemporaryDirectory(async (root) => {
    const tree = path.join(root, "tree");
    const directory = "fonts/pk/ljfour/public/cm";
    const names = ["cmtt10.600pk", "cmtt10.300pk", "cmtt10.720gf", "cmtt10.log", "cmtt10.pk", "cmtt10.0pk", "cmtt10.gf"]
      .map((name) => directory + "/" + name);
    names.push("tex/latex/cmtt10.600pk");
    await makeTree(tree, Object.fromEntries(names.map((name) => [name, name])));
    const listing = { files: names.map((name) => listed(tree, "pk", name)), asked: [] };
    assert.deepEqual((await selectFiles(listing, { directories: DEFAULT_DIRECTORIES })).selected, []);
    listing.asked.push(path.join(tree, names[0]));
    const asked = await selectFiles(listing, { onlyAsked: true });
    assert.deepEqual(asked.selected.map(({ name }) => name), [names[0]]);
    const { selected } = await selectFiles(listing, { directories: ["fonts/pk", "tex/latex"] });
    assert.deepEqual(selected.map(({ name }) => name), names.slice(0, 3));
    const out = path.join(root, "out");
    await writeTexFiles(out, { selected, format: Buffer.from("format"), formatKey: "key" });
    const index = JSON.parse(await readFile(path.join(out, "index.json"), "utf8"));
    assert.deepEqual(Object.keys(index.files.pk), ["cmtt10.600pk", "cmtt10.300pk", "cmtt10.720gf"]);
    assert.deepEqual(index.prefetch, [index.files.pk["cmtt10.600pk"][1]]);
  }));

test("explicit METAFONT requests prepare one GF per resolution and keep existing files", () =>
  inTemporaryDirectory(async (root) => {
    const selected = [{ kind: "pk", name: "fonts/pk/cmtt10.600pk" }];
    const requests = [];
    const run = async (program, args, { cwd }) => {
      assert.equal(program, "mf");
      const request = path.basename(cwd);
      const dpi = request.split(".")[1];
      requests.push(request);
      assert.equal(args.at(-1), `\\mode:=ljfour; mag:=${dpi}/600; nonstopmode; input cmtt10.mf`);
      await makeTree(cwd, { [`${request}gf`]: "gf", "cmtt10.tfm": "tfm" });
    };
    await addMetafonts(root, selected, ["cmtt10.300", "cmtt10.300", "cmtt10.600", "cmtt10.720"], run);
    assert.deepEqual(requests, ["cmtt10.300", "cmtt10.720"]);
    assert.deepEqual(selected.map(({ name }) => path.basename(name)), [
      "cmtt10.600pk", "cmtt10.300gf", "cmtt10.tfm", "cmtt10.720gf"
    ]);
    for (const name of ["../cm.600", "foo;bar.600", "bar 10.300", "-x.600", "cm.0", "cm.2401", "cm.600pk"]) {
      await assert.rejects(addMetafonts(root, selected, [name], run), /Expected --metafont/);
    }
    assert.deepEqual(requests, ["cmtt10.300", "cmtt10.720"]);
  }));

test("files are stored once by contents and old ones are removed", () =>
  inTemporaryDirectory(async (root) => {
    const tree = path.join(root, "tree");
    await makeTree(tree, { "tex/x/a.sty": "same", "tex/y/a.sty": "same", "tex/y/b.sty": "other" });
    const out = path.join(root, "out");
    const stale = `${"a".repeat(32)}.bin`;
    await makeTree(out, {
      [`files/${stale}`]: "old", [`files/${stale}.part`]: "half", "files/notes.txt": "of the user"
    });
    const file = (name, asked = false) => ({ kind: "tex", name, path: path.join(tree, name), asked });
    const input = {
      selected: [file("tex/x/a.sty"), file("tex/y/a.sty"), file("tex/y/b.sty", true)],
      format: Buffer.from("format"), formatKey: "key"
    };
    const { sizes, prefetch } = await writeTexFiles(out, input);
    const text = await readFile(path.join(out, "index.json"), "utf8");
    const index = JSON.parse(text);
    assert.deepEqual(index.dirs, ["tex/x", "tex/y"]);
    const [, same, , again] = index.files.tex["a.sty"];
    assert.equal(same, again);
    const [, other] = index.files.tex["b.sty"];
    assert.deepEqual(index.prefetch, [other]);
    assert.equal(index.format_key, "key");
    assert.deepEqual(
      (await readdir(path.join(out, "files"))).sort(),
      [...[same, other, index.format].map((digest) => `${digest}.bin`), "notes.txt"].sort()
    );
    const read = async (digest) =>
      gunzipSync(await readFile(path.join(out, "files", `${digest}.bin`))).toString();
    assert.deepEqual([await read(same), await read(other), await read(index.format)], ["same", "other", "format"]);
    assert.equal(sizes.tex.files, 3);
    assert.equal(prefetch.files, 1);
    // Nothing tells where the files came from.
    assert.equal(text.includes(root), false);
    await writeTexFiles(out, input);
    assert.equal(await readFile(path.join(out, "index.json"), "utf8"), text);
  }));
