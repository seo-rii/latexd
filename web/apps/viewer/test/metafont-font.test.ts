import assert from "node:assert/strict";
import test from "node:test";

import { buildMetafont } from "../src/lib/metafont-font.ts";
import { executeMetafont, type MfGlyph, type MfShape } from "../src/lib/metafont.ts";

function rect(a: number, b: number, c: number, d: number): MfShape {
  return { kind: "fill", points: [[a,b],[c,b],[c,d],[a,d]], closed: true, pen: 0 };
}

const block: MfGlyph = { code: 65, width: 8, height: 7, depth: 2, italic: 0, shapes: [rect(1,-2,6,4)] };

function words(bytes: Uint8Array, offset: number, length: number) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return Array.from({ length }, (_, i) => view.getInt32(offset + i * 4));
}

test("METAFONT writes matching TFM and PK checksums, advance, descender and unpadded rows", () => {
  const font = { designSize: 10, glyphs: [block] };
  const { tfm, pk } = buildMetafont(font, 600);
  assert.deepEqual(words(tfm, 0, 16), [
    0x00100002, 0x00410041, 0x00020002, 0x00020001, 0, 0,
    0x7a426ddb, 10485760, 0x01110000, 0, 838861, 0, 734003, 0, 209715, 0
  ]);
  assert.deepEqual([...pk.slice(0, 3)], [247, 89, 0]);
  assert.deepEqual(words(pk, 3, 4), [10485760, 0x7a426ddb, 544093, 544093]);
  assert.equal(pk[19], 0xe7);
  assert.deepEqual(words(pk, 20, 9), [32, 65, 838861, 66 * 65536, 0, 5, 6, -1, 3]);
  assert.deepEqual([...pk.slice(56)], [255, 255, 255, 252, 245, 246, 246, 246]);
  const larger = buildMetafont(font, 1200);
  assert.deepEqual(larger.tfm, tfm);
  assert.deepEqual(words(larger.pk, 11, 2), [1088186, 1088186]);
  assert.deepEqual(words(larger.pk, 32, 1), [133 * 65536]);
  assert.deepEqual(words(buildMetafont(font, 720).pk, 11, 2), [652910, 652910]);
});

test("METAFONT resolves steep and shallow pixel-center crossings in either contour order", () => {
  const cases: [MfShape["points"], number[], number[]][] = [
    [[[0,0],[3,0],[3,5]], [3,4,0,3], [0x2d,0xf0]],
    [[[-2,-1],[1,-1],[-2,4]], [3,4,2,2], [0x93,0x70]],
    [[[0,0],[5,0],[5,3]], [4,3,-1,2], [0x17,0xf0]]
  ];
  for (const [points, box, bits] of cases) {
    for (const contour of [points, [...points].reverse()]) {
      const glyph = { ...block, shapes: [{ ...block.shapes[0], points: contour }] };
      const { pk } = buildMetafont({ designSize: 10, glyphs: [glyph] }, 600);
      assert.deepEqual(words(pk, 40, 4), box);
      assert.deepEqual([...pk.slice(56, 58)], bits);
    }
  }
});

test("METAFONT diagonal rounding keeps tight extrema next to corners stable", () => {
  // Raster boxes and packed rows from mf in ljfour mode.
  for (const [a, b, x, y, bits] of [
    [1.5, 1, 4, 2, [0x7b, 0xf0]],
    [1.5, 1.5, 4, 2, [0x7b, 0xf0]],
    [2, 2, 4, 2, [0x7b, 0xf0]],
    [2, 2, 6, 3, [0x1e, 0x1f, 0xef, 0xfc]]
  ] as const) {
    const font = executeMetafont(`
      mode_setup; font_size 10pt#; beginchar(65,8pt#,7pt#,2pt#);
        fill origin..tension ${a} and ${b}..(${x},${y})..tension ${b} and ${a}..(${2*x},0)--cycle;
      endchar; end`, 600);
    const { pk } = buildMetafont(font, 600);
    assert.deepEqual(words(pk, 40, 4), [2*x-2, y, -1, y-1]);
    assert.deepEqual([...pk.slice(56, 56 + bits.length)], bits);
  }
});

test("METAFONT preserves sparse codes and blank glyphs alongside polygons, strokes and counters", () => {
  const glyphs: MfGlyph[] = [
    { ...block, code: 71, shapes: [rect(-1,-2,6,4), { ...rect(0,0,5,3), kind: "unfill" }] },
    { ...block, width: 6, height: 5, depth: 1, shapes: [
      { kind: "draw", points: [[0,0],[5,0]], closed: false, pen: 2 }
    ] },
    { code: 90, width: 0, height: 0, depth: 0, italic: 0, shapes: [] },
    { code: 67, width: 3.5, height: 2, depth: 0, italic: 1.5, shapes: [
      { kind: "fill", points: [[0,0],[3,0],[3,3]], closed: true, pen: 0 }
    ] }
  ];
  const { tfm, pk } = buildMetafont({ designSize: 10, glyphs }, 600);
  assert.deepEqual(words(tfm, 24, 5), [0x3f2ad7a3, 10485760, 0x03210000, 0, 0x02100400]);
  assert.equal(tfm[132], 1);
  assert.deepEqual(words(pk, 40, 4), [7, 2, 1, 0]);
  assert.deepEqual([...pk.slice(56, 58)], [255, 252]);
  assert.deepEqual(words(pk, 79, 4), [2, 2, -1, 1]);
  assert.equal(pk[95], 0x70);
  assert.deepEqual(words(pk, 117, 4), [7, 6, 1, 3]);
  assert.deepEqual([...pk.slice(133, 139)], [255, 6, 12, 31, 255, 192]);
  assert.deepEqual(words(pk, 140, 9), [28, 90, 0, 0, 0, 0, 0, 0, 0]);
});

test("METAFONT subtracts a layer of ink, including at shared stroke vertices", () => {
  const line: MfShape = { kind: "draw", points: [[0,0],[3,0],[5,0]], closed: false, pen: 2 };
  const shapes: MfShape[] = [line, { ...line, kind: "undraw" }, ...block.shapes, ...block.shapes,
    { ...block.shapes[0], kind: "unfill" }];
  const render = (glyph: MfGlyph) => buildMetafont({ designSize: 10, glyphs: [glyph] }, 600);
  assert.deepEqual(render({ ...block, shapes }), render(block));
});

test("METAFONT rejects invalid metrics and bounds memory and work before painting", () => {
  const build = (...glyphs: MfGlyph[]) => buildMetafont({ designSize: 10, glyphs }, 600);
  assert.throws(() => build(block, block), /duplicate/);
  assert.throws(() => build({ ...block, width: Infinity }), /metric/);
  assert.throws(() => build({ ...block, shapes: [rect(0,0,NaN,1)] }), /coordinate/);
  assert.throws(() => build({ ...block, shapes: [rect(0,0,4096,4096)] }), /dimensions/);
  assert.throws(() => build({ ...block, shapes: Array(100).fill(rect(0,0,1024,1024)) }), /work limit/);
});
