import assert from "node:assert/strict";
import test from "node:test";

import { MetafontProject } from "../src/lib/metafont-project.ts";
import type { TexFileIndex } from "../src/lib/tex-files.ts";

const empty: TexFileIndex = {
  version: 1, format_key: "", format: "", dirs: [], files: {}, prefetch: []
};
const source = new TextEncoder().encode(`mode_setup; font_size 10pt#;
  beginchar("A",6pt#,5pt#,0); fill (0,0)--(w,0)--(w,h)--cycle; endchar; end`);

test("a project font is generated only when requested and cached per resolution", () => {
  const fonts = new MetafontProject(new Map([
    ["local/demo.MF", source], ["bad.mf", new Uint8Array([255])]
  ]));
  const tfm = fonts.find(empty, "tfm", "local/demo.tfm")!;
  assert.equal(tfm.path, "local/demo.tfm");
  assert.equal(tfm.data, fonts.find(empty, "tfm", tfm.path)?.data);
  const pk = fonts.find(empty, "pk", "local/demo.600pk")!;
  assert.equal(pk.data, fonts.find(empty, "pk", pk.path)?.data);
  assert.notDeepEqual(pk.data, fonts.find(empty, "pk", "local/demo.720pk")?.data);
  assert.equal(fonts.find(empty, "pk", "demo.600pk"), null);
  assert.equal(fonts.find(empty, "tex", "bad.tfm"), null);
  assert.throws(() => fonts.find(empty, "tfm", "bad.tfm"), /bad.tfm from bad.mf/);
});

test("an existing TFM, PK or matching GF takes priority over source", () => {
  const fonts = new MetafontProject(new Map([
    ["demo.mf", source], ["Demo.tfm", source], ["demo.600pk", source], ["demo.720gf", source]
  ]));
  assert.equal(fonts.find(empty, "tfm", "demo.tfm"), null);
  assert.equal(fonts.find(empty, "pk", "demo.600pk"), null);
  assert.equal(fonts.find(empty, "pk", "demo.720pk"), null);
  const index = { ...empty, dirs: ["fonts"], files: { pk: { "demo.300gf": [0, "a".repeat(32)] } } };
  assert.equal(fonts.find(index, "pk", "demo.300pk"), null);
  assert.ok(fonts.find(index, "pk", "demo.360pk"));
});

test("input resolves only against project font sources and follows edits", () => {
  const project = new Map([["demo.mf", new TextEncoder().encode("input parts/box;")]]);
  assert.throws(() => new MetafontProject(project).find(empty, "tfm", "demo.tfm"), /parts\/box.mf/);
  project.set("parts/box.MF", source);
  const before = new MetafontProject(project).find(empty, "pk", "demo.600pk")!;
  project.set("parts/box.MF", new TextEncoder().encode(new TextDecoder().decode(source).replace("w,h", "w,h/2")));
  const after = new MetafontProject(project).find(empty, "pk", "demo.600pk")!;
  assert.notDeepEqual(before.data, after.data);
});
