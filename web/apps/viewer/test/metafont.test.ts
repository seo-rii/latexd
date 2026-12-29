import assert from "node:assert/strict";
import test from "node:test";

import { executeMetafont } from "../src/lib/metafont.ts";

const box = `
% All sizes ending in # are measured before magnification.
mode_setup;
font_size 10pt#;
u#:=1pt#;
v#=.5pt#;
define_pixels(u);
define_whole_pixels(v);
beginchar("A",6u#,4u#,2u#);
  "A frame";
  z1=(0,-d); z2=(w,-d); x3=w; y3=h; z4=(0,h);
  fill z1--z2--z3--z4--cycle;
  unfill (v,0)--(w-v,0)--(w-v,h-v)--(v,h-v)--cycle;
  italcorr .25pt#;
endchar;
end`;

test("METAFONT keeps physical metrics and rounds the drawing dimensions at the requested dpi", () => {
  const font = executeMetafont(box, 600);
  assert.deepEqual(font, {
    designSize: 10,
    glyphs: [{
      code: 65, width: 6, height: 4, depth: 2, italic: 0.25,
      shapes: [
        { kind: "fill", points: [[0,-17],[50,-17],[50,33],[0,33]], closed: true, pen: 0 },
        { kind: "unfill", points: [[4,0],[46,0],[46,29],[4,29]], closed: true, pen: 0 }
      ]
    }]
  });
  const larger = executeMetafont(box, 720).glyphs[0];
  assert.equal(larger.width, 6);
  assert.deepEqual(larger.shapes[0].points, [[0,-20],[60,-20],[60,40],[0,40]]);
  assert.deepEqual(larger.shapes[1].points[0], [5, 0]);
});

test("METAFONT evaluates literal fractions, pair arithmetic and circular pens", () => {
  const font = executeMetafont(`
    mode_setup; font_size 1pc#;
    beginchar(70 + 1,7pt#,6pt#,0);
      pickup pencircle scaled 2;
      pair p; p := (1/3w,round(1/2h));
      draw origin--p--(2p + (1,0));
      undraw (0,h)--(w,0) withpen pencircle scaled 1;
      drawdot (xpart p,ypart p);
    endchar; end.`, 600);
  assert.equal(font.designSize, 12);
  const glyph = font.glyphs[0];
  assert.equal(glyph.code, 71);
  const third = Math.round(58 * 65536 / 3) / 65536;
  assert.deepEqual(glyph.shapes, [
    { kind: "draw", points: [[0,0],[third,25],[2 * third + 1,50]], pen: 2, closed: false },
    { kind: "undraw", points: [[0,50],[58,0]], pen: 1, closed: false },
    { kind: "draw", points: [[third,25]], pen: 2, closed: false }
  ]);
});

test("METAFONT loops build glyphs with subscripted coordinates and local counters", () => {
  const font = executeMetafont(`
    mode_setup; font_size 11pt#; i:=2;
    for c=66 downto 65:
      beginchar(c,8pt#,5pt#,0);
      for i=0 upto 2:
        z[i]=(2i,i+1);
      endfor
      pickup pencircle scaled i;
      draw z0--z1--z2;
      for x=1 step 2 until 4: draw (x,0)--(x,h); endfor
      for j=2,3: drawdot (j,j); endfor
      endchar;
    endfor
    end`, 600);
  assert.deepEqual(font.glyphs.map(g => g.code), [66,65]);
  assert.deepEqual(font.glyphs[0].shapes, font.glyphs[1].shapes);
  assert.deepEqual(font.glyphs[0].shapes.map(s => s.points), [
    [[0,1],[2,2],[4,3]], [[1,0],[1,42]], [[3,0],[3,42]], [[2,2]], [[3,3]]
  ]);
  assert.equal(font.glyphs[0].shapes[0].pen, 2);
});

test("METAFONT leaves no partial font when a statement or a glyph is invalid", () => {
  for (const source of [
    "input plain; end",
    "mode_setup; font_size 10pt#; end",
    "beginchar(256,1,1,0); endchar; end",
    "beginchar(65,1,1,0); beginchar(66,1,1,0); endchar; end",
    "beginchar(65,1,1,0); endchar; beginchar(65,2,2,0); endchar; end",
    "beginchar(65,1,1,0); fill origin--(1,1)--(1,0); endchar; end",
    "beginchar(65,1,1,0); fill origin..(1,1)..(1,0)..cycle; endchar; end",
    "beginchar(65,1,1,0); z1=origin; endchar; beginchar(66,1,1,0); z2=z1; endchar; end",
    "beginchar(65,1,1,0); end",
    "beginchar(65,1,1,0); endchar;",
    "beginchar(65,1,1,0); endchar; end more",
    "a:=1 / 0; end",
    "a:=sqrt(-1); end"
  ]) assert.throws(() => executeMetafont(source, 600), /METAFONT line/);
  assert.throws(() => executeMetafont("mode_setup;\nobject.js(); end", 600), /line 2/);
  assert.throws(() => executeMetafont(box, 0), /resolution/);
});

test("METAFONT accounts for skipped bodies, loop expansion and expression nesting", () => {
  assert.throws(() => executeMetafont(" ".repeat(300000), 600), /exceeds/);
  assert.throws(() => executeMetafont(";".repeat(65537), 600), /tokens/);
  assert.throws(() => executeMetafont("a:=" + "(".repeat(100) + "1" + ")".repeat(100) + "; end", 600), /nesting/);
  assert.throws(() => executeMetafont("for i=2 step 0 until 2: endfor end", 600), /nonzero/);
  assert.throws(() => executeMetafont("for i=1 upto 200: for j=1 upto 200: endfor endfor end", 600), /iteration limit/);
  assert.throws(() => executeMetafont("for i=2 upto 1: x:=2; end", 600), /unexpected end/);
});

test("METAFONT unit conversions include the magnification and unit rounding steps", () => {
  const source = "mode_setup; font_size 10pt#; beginchar(65,4pt#,1pt#,0);" +
    "pickup pencircle; draw (pt,pc)--(in,bp)--(cm,mm)--(dd,cc); endchar; end";
  // Scaled coordinates from METAFONT with mode:=ljfour; mag:=dpi/600.
  for (const [dpi, ...coords] of [
    [300, 272046, 3264554, 19660800, 273067, 7740493, 774047, 291091, 3493092],
    [600, 544093, 6529109, 39321600, 546133, 15480986, 1548095, 582183, 6986196],
    [720, 652910, 7834910, 47185800, 655358, 18577136, 1857709, 698618, 8383416],
    [1000, 906824, 10881881, 65536200, 910225, 25801722, 2580166, 970308, 11643696],
    [1200, 1088186, 13058217, 78643200, 1092267, 30961972, 3096190, 1164367, 13972404]
  ]) {
    const { points } = executeMetafont(source, dpi).glyphs[0].shapes[0];
    assert.deepEqual(points.flat().map(n => n * 65536), coords);
  }
});

test("METAFONT input reads nested project files, ignoring comments and character titles", () => {
  const files = new Map([
    ["params.mf", "font_size 10pt#; input parts/unit % input absent\nendinput; input absent;"],
    ["parts/unit.mf", "u# := .5pt#;"],
    ["parts/letter-a.mf", 'beginchar("A",6u#,4u#,0); "input absent"; input pen; draw origin--(w,h); endchar;'],
    ["pen.mf", "pickup pencircle scaled 2;"]
  ]);
  const reads: string[] = [];
  const font = executeMetafont(
    'mode_setup; % input nonexistent\ninput ./params; input "parts/letter-a.mf"; input pen; end', 600,
    name => { reads.push(name); return files.get(name); }
  );
  assert.deepEqual(reads, ["params.mf", "parts/unit.mf", "parts/letter-a.mf", "pen.mf", "pen.mf"]);
  assert.equal(font.designSize, 10);
  assert.equal(font.glyphs[0].width, 3);
  assert.deepEqual(font.glyphs[0].shapes, [
    { kind: "draw", points: [[0,0],[25,17]], closed: false, pen: 2 }
  ]);
});

test("METAFONT rejects missing inputs, invalid project paths and recursive expansion", () => {
  const run = (resolve?: (name: string) => string | undefined) =>
    executeMetafont("input a; end", 600, resolve);
  assert.throws(() => run(), /input not found: a\.mf/);
  assert.throws(() => run(() => undefined), /input not found: a\.mf/);
  assert.throws(() => run(() => "input ./a.mf;"), /input cycle/);
  assert.throws(() => run(name => name === "a.mf" ? "input b;" : "input a;"), /input cycle/);
  assert.throws(() => run(() => "mode_setup;\n@"), /line 2 in a\.mf/);
  for (const path of ["../a", "d/../a", "/a", "a//b", "a\\b", "C:/a", "a.tex", '"../a.mf"']) {
    assert.throws(() => executeMetafont("input " + path + "; end", 600, () => assert.fail()), /invalid input path/);
  }
  let index = 0;
  assert.throws(() => run(() => "input b" + index++ + ";"), /input limit/);
  assert.throws(() => executeMetafont("input a;".repeat(129), 600, () => ""), /input limit/);
  assert.throws(() => executeMetafont("input a; input a;", 600, () => " ".repeat(150000)), /exceeds/);
});
