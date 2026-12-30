import assert from "node:assert/strict";
import test from "node:test";

import { buildMetafont } from "../src/lib/metafont-font.ts";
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

test("METAFONT subdivides explicit cubics in pixels and keeps the ends of mixed paths", () => {
  const source = `
    mode_setup; font_size 10pt#;
    beginchar("A",8pt#,7pt#,2pt#);
      z1=origin; z2=(0,8); z3=(8,8); z4=(8,0);
      fill z1..controls z2 and z3..z4--cycle;
      unfill z1--z4..controls (4,8)..cycle;
      pickup pencircle scaled 2;
      draw (-2,0)--z1..controls z2 and z3..z4--(10,0);
      undraw z1..controls z2/2 and z3/2..z4 withpen pencircle scaled 1;
    endchar; end`;
  const [arch, inner, stroke, erase] = executeMetafont(source, 600).glyphs[0].shapes;
  assert.deepEqual(arch.points[0], [0,0]);
  assert.deepEqual(arch.points.at(-1), [8,0]);
  assert.deepEqual(arch.points[Math.floor(arch.points.length / 2)], [4,6]);
  assert.equal(arch.closed, true);
  assert.deepEqual(inner.points.slice(0, 2), [[0,0],[8,0]]);
  assert.deepEqual(inner.points[(inner.points.length + 1) / 2], [4,6]);
  assert.notDeepEqual(inner.points.at(-1), inner.points[0]);
  assert.equal(inner.closed, true);
  assert.deepEqual(stroke.points, [[-2,0], ...arch.points, [10,0]]);
  assert.equal(stroke.closed, false);
  assert.equal(stroke.pen, 2);
  assert.equal(erase.kind, "undraw");
  assert.equal(erase.pen, 1);
  assert.ok(erase.points.some(([x, y]) => x === 2.5 && y === 3));
});

test("METAFONT explicit cubic fills agree with mf on integral, repeated and paired controls", () => {
  // Reference rows from synthetic programs run with mode:=ljfour at 600 dpi.
  const top = [0x3c,0x7e,0x7e,0xff,0xff,0xff];
  const cases: [string, number[]][] = [
    ["origin..controls (2,2) and (4,4)..(6,6)--(0,6)--cycle", [0xff,0xef,0x38,0xc2,0x00]],
    ["origin..controls (0,8) and (8,8)..(8,0)--cycle", top],
    ["origin--(8,0)..controls (4,8)..cycle", [0x18,0x3c,0x3c,0x7e,0x7e,0xff]],
    ["origin..controls (0,8) and (8,8)..(8,0)..controls (8,-8) and (0,-8)..cycle",
      [...top, ...[...top].reverse()]]
  ];
  for (const [path, rows] of cases) {
    const source = "mode_setup; font_size 10pt#; beginchar(65,8pt#,7pt#,2pt#); fill "
      + path + "; endchar; end";
    const { pk } = buildMetafont(executeMetafont(source, 600), 600);
    assert.deepEqual([...pk.slice(56, 56 + rows.length)], rows);
  }
});

test("METAFONT automatic open curves follow the measured cubic control points", () => {
  const points = (path: string) => executeMetafont(
    "mode_setup; font_size 10pt#; beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; draw "
      + path + "; endchar; end", 600
  ).glyphs[0].shapes[0].points;
  // Explicit controls printed by mf for the same synthetic paths.
  const arch = points("origin..(4,4)..(8,0)");
  assert.deepEqual(arch, points("origin..controls (0,2.20914) and (1.79086,4)..(4,4)"
    + "..controls (6.20914,4) and (8,2.20914)..(8,0)"));
  assert.deepEqual(points("(-2,0)--origin..(4,4)..(8,0)--(10,0)"), [[-2,0], ...arch, [10,0]]);
  assert.deepEqual(points("origin..(8,0)"), [[0,0],[8,0]]);
  assert.deepEqual(points("origin..(4,8)..(4,8)..(8,0)"), [[0,0],[4,8],[4,8],[8,0]]);
  assert.deepEqual(points("origin..(8,0)..origin"), points("origin..controls (0,-5.33333) and (8,-5.33333)"
    + "..(8,0)..controls (8,5.33333) and (0,5.33333)..origin"));

  const smooth = points("origin..(5,9)..(12,6)..(20,0)");
  const manual = points("origin..controls (-2.02791,3.92477) and (0.5963,8.64833)..(5,9)"
    + "..controls (7.62381,9.20952) and (9.89644,7.58646)..(12,6)"
    + "..controls (14.66133,3.99289) and (17.328,1.99289)..(20,0)");
  assert.equal(smooth.length, manual.length);
  for (const [i, [x,y]] of smooth.entries()) {
    assert.ok(Math.abs(x - manual[i][0]) <= 1/65536);
    assert.ok(Math.abs(y - manual[i][1]) <= 1/65536);
  }
});

test("METAFONT fits open and cyclic paths with independent tensions", () => {
  const points = (path: string) => executeMetafont(
    "mode_setup; beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; draw "
      + path + "; endchar; end", 600
  ).glyphs[0].shapes[0].points;
  assert.deepEqual(points("origin..tension 1..(4,4)..(8,0)"), points("origin..(4,4)..(8,0)"));
  // Explicit controls printed by mf for the same paths. The floating
  // point endpoint curl can differ slightly from its fixed point value.
  // Compare the subdivided paths within 1/1024 of a device pixel.
  for (const [path, manual] of [
    ["origin..tension 1.5..(4,4)..tension 1.5..(8,0)",
      "origin..controls (.00002,1.47276) and (2.52724,4)..(4,4)"
        + "..controls (5.47276,4) and (7.99998,1.47276)..(8,0)"],
    ["origin..tension 1.25 and 1.5..(5,9)..tension 2 and .8..(12,6)..(20,0)",
      "origin..controls (-2.17242,2.90517) and (1.73857,8.9381)..(5,9)"
        + "..controls (6.30386,9.02475) and (9.21562,7.66629)..(12,6)"
        + "..controls (14.86806,4.28363) and (17.54922,2.27274)..(20,0)"],
    ["origin..tension .9 and 1.7..(4,5)..tension 1.3..(9,2)..tension 1.5 and .8..cycle",
      "origin..controls (-.36601,2.77043) and (2.5236,4.85571)..(4,5)"
        + "..controls (5.63857,5.16014) and (8.32338,3.50981)..(9,2)"
        + "..controls (10.85187,-2.13226) and (1.23775,-9.3687)..cycle"]
  ]) {
    const actual = points(path), expected = points(manual);
    assert.equal(actual.length, expected.length);
    for (const [i, [x,y]] of actual.entries()) {
      assert.ok(Math.abs(x - expected[i][0]) <= 1/1024, [path,i,x,expected[i][0]].join(" "));
      assert.ok(Math.abs(y - expected[i][1]) <= 1/1024, [path,i,y,expected[i][1]].join(" "));
    }
  }
});

test("METAFONT solves endpoint directions, corner tangents and endpoint curls", () => {
  const points = (path: string) => executeMetafont(
    "mode_setup; beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; draw "
      + path + "; endchar; end", 600
  ).glyphs[0].shapes[0].points;
  // Controls printed by mf for the directed paths, in device pixels.
  const cases = [
    ["origin{up}..{right}(4,4)", "origin..controls (0,2.20914) and (1.79086,4)..(4,4)"],
    ["origin{dir 60}..(6,0)", "origin..controls (1.33333,2.3094) and (4.66667,2.3094)..(6,0)"],
    ["origin{dir 60}..{dir -60}(8,0)", "origin..controls (1.77777,3.07921) and (6.22223,3.07921)..(8,0)"],
    ["origin{3,4}..tension 1.25 and 1.5..(5,9)..{dir -20}(12,6)..(20,0)",
      "origin..controls (1.68045,2.2406) and (2.97902,7.7128)..(5,9)"
        + "..controls (7.54358,10.62006) and (9.4676,6.92174)..(12,6)"
        + "..controls (15.20119,4.83485) and (17.98514,2.74689)..(20,0)"],
    ["origin..{up}(4,4){down}..(8,0)", "origin..controls (2.20914,0) and (4,1.79086)..(4,4)"
      + "..controls (4,1.79086) and (5.79086,0)..(8,0)"],
    ["origin{curl 0}..(4,4)..{curl 2}(8,0)",
      "origin..controls (0.98575,1.70737) and (2.10187,3.4914)..(4,4)"
        + "..controls (6.91153,4.78014) and (9.22092,2.1147)..(8,0)"],
    ["origin{curl .5}..tension 1.25 and 1.5..(5,9)..tension 2 and .8..{curl 2}(12,6)",
      "origin..controls (.65608,2.73656) and (3.22478,7.4671)..(5,9)"
        + "..controls (6.62413,10.40242) and (12.90288,10.17131)..(12,6)"],
    ["origin..(4,5){right}..(9,2)..cycle",
      "origin..controls (-.71133,2.52765) and (1.302,5)..(4,5)"
        + "..controls (6.23973,5) and (8.50348,4.07095)..(9,2)"
        + "..controls (10.35391,-3.64708) and (1.69226,-6.01332)..cycle"],
    ["origin{right}..(4,4)..{right}cycle",
      "origin..controls (2.6942,0) and (4.83238,1.99045)..(4,4)"
        + "..controls (0.69171,11.98694) and (-7.86217,0)..cycle"]
  ];
  for (const [path, manual] of cases) {
    const actual = points(path), expected = points(manual);
    assert.equal(actual.length, expected.length, path);
    for (const [i, [x,y]] of actual.entries()) {
      assert.ok(Math.abs(x - expected[i][0]) <= 1/1024, path);
      assert.ok(Math.abs(y - expected[i][1]) <= 1/1024, path);
    }
  }
  const arch = points("origin..(4,4)..(8,0)");
  for (const path of ["origin{up}..(4,4)..(8,0)", "origin..{dir 0}(4,4)..(8,0)",
    "origin..(4,4){right}..(8,0)", "origin{0,0}..(4,4)..(8,0)"]) {
    assert.deepEqual(points(path), arch);
  }
  assert.deepEqual(points("origin..(4,4){curl 0}..(8,0)"), [[0,0],[4,4],[8,0]]);
  for (const path of ["origin{curl -1}..(4,4)", "origin{up..(4,4)", "origin..{1}(4,4)",
    "origin{up}--(4,4)", "origin..(4,4){down}", "origin..{1,}(4,4)"]) {
    assert.throws(() => points(path), /METAFONT line/);
  }
});

test("METAFONT fits automatic runs next to controls and across a closing edge", () => {
  const points = (path: string) => executeMetafont(
    "mode_setup; beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; draw "
      + path + "; endchar; end", 600
  ).glyphs[0].shapes[0].points;
  // Each automatic span uses the adjacent explicit tangent, even when
  // the span straddles the first point of a closed path.
  for (const [path, manual] of [
    ["origin..(4,4)..controls (6,4)..(8,0)",
      "origin..controls (0,2.20914) and (1.79086,4)..(4,4)..controls (6,4)..(8,0)"],
    ["origin..controls (2,4)..(4,4)..(8,0)",
      "origin..controls (2,4)..(4,4)..controls (6.20914,4) and (8,2.20914)..(8,0)"],
    ["origin..(4,4)--(8,0)..cycle",
      "origin..controls (-.4578,2.37314) and (1.62686,4.4578)..(4,4)--(8,0)"
        + "..controls (7.15065,-4.40282) and (.84935,-4.40282)..cycle"]
  ]) {
    const actual = points(path), expected = points(manual);
    assert.equal(actual.length, expected.length, path);
    for (const [i, [x,y]] of actual.entries()) {
      assert.ok(Math.abs(x - expected[i][0]) <= 1/65536, path);
      assert.ok(Math.abs(y - expected[i][1]) <= 1/65536, path);
    }
  }
});

test("METAFONT solves the tangent at the seam of an automatic cycle", () => {
  const shape = (path: string) => executeMetafont(
    "mode_setup; beginchar(65,8pt#,7pt#,2pt#); fill " + path + "; endchar; end", 600
  ).glyphs[0].shapes[0];
  const cycle = shape("origin..(4,5)..(9,2)..cycle");
  // Controls reported by mf for an asymmetric loop with unequal chords.
  const reference = shape("origin..controls (-0.5866,2.40294) and (1.39133,4.62112)..(4,5)"
    + "..controls (6.28152,5.33136) and (8.5667,4.16086)..(9,2)"
    + "..controls (10.18384,-3.90381) and (1.42798,-5.84952)..cycle");
  assert.ok(cycle.closed);
  assert.notDeepEqual(cycle.points.at(-1), cycle.points[0]);
  assert.equal(cycle.points.length, reference.points.length);
  for (const [i, [x,y]] of cycle.points.entries()) {
    assert.ok(Math.abs(x - reference.points[i][0]) <= 1/65536);
    assert.ok(Math.abs(y - reference.points[i][1]) <= 1/65536);
  }
  assert.deepEqual(shape("origin..(8,0)..cycle"), shape("origin..controls (0,-5.33333) and (8,-5.33333)"
    + "..(8,0)..controls (8,5.33333) and (0,5.33333)..cycle"));
});

test("METAFONT automatic joins respect closing edges and a circular pen", () => {
  // Packed reference pixels from synthetic 600 dpi ljfour glyphs.
  const cases: [string, number[]][] = [
    ["fill origin..(4,4)..(8,0)--cycle", [0x3c,0x7e,0xff,0xff]],
    ["fill origin..(4,6)..(8,0)--cycle", [0x3c,0x7e,0xff,0xff,0xff,0xff]],
    ["fill origin--(8,0)..(4,4)..cycle", [0x3c,0x7e,0xff,0xff]],
    ["fill origin..(4,4)..(8,0)..(4,-4)..cycle", [0x3c,0x7e,0xff,0xff,0xff,0xff,0x7e,0x3c]],
    ["draw origin..(4,6)..(8,0)", [0x1e,0x1f,0xee,0x1f,0x03,0xc0,0xf0,0x3c,0x0f,0x03]]
  ];
  for (const [path, rows] of cases) {
    const source = "mode_setup; font_size 10pt#; beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; "
      + path + "; endchar; end";
    const { pk } = buildMetafont(executeMetafont(source, 600), 600);
    assert.deepEqual([...pk.slice(56, 56 + rows.length)], rows);
  }
});

test("METAFONT rounds curved fills on the selected device grid before rasterization", () => {
  // Rows measured with the ljfour mode, varying only autorounding.
  for (const [level, rows] of [
    [0, [0x18,0x7e,0x7e,0xff]], [1, [0x18,0x7e,0x7e,0xff]], [2, [0x3c,0x7e,0xff,0xff]]
  ] as const) {
    const source = "mode_setup; font_size 10pt#; autorounding:=" + level + "; "
      + "beginchar(65,8pt#,7pt#,2pt#); fill origin..tension 1.5..(4,4)..tension 1.5..(8,0)--cycle; endchar; end";
    const font = executeMetafont(source, 600);
    const original = structuredClone(font);
    const { pk } = buildMetafont(font, 600);
    assert.deepEqual([...pk.slice(56,60)], rows);
    assert.deepEqual(font, original);
  }
});

test("METAFONT bounds cubic expansion and rejects unsupported and malformed joins", () => {
  const run = (body: string) => executeMetafont(
    "beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 2; " + body + " endchar; end", 600);
  for (const path of [
    "draw origin..;", "draw origin..tension .74..(8,0);",
    "draw origin..tension 1 and .5..(8,0);", "draw origin..tension 1 and ..(8,0);",
    "drawdot origin..(8,0);",
    "draw origin..(4,4)..controls (6,4) and ..(8,0);",
    "draw origin{up}..controls (2,4)..(4,4)..(8,0);",
    "draw origin..controls 3 and (8,8)..(8,0);",
    "draw origin..controls (0,8) and ..(8,0);",
    "draw origin..controls (0,8)--(8,0);",
    "drawdot origin..controls (0,8)..cycle;"
  ]) assert.throws(() => run(path), /METAFONT line/);
  assert.throws(() => run(
    "for i=1 upto 500: draw origin..(1500,1500)..(3000,0); endfor"
  ), /too many path points/);
  assert.throws(() => run(
    "for i=1 upto 500: draw origin..(1500,1500)..(3000,0)..cycle; endfor"
  ), /too many path points/);
  const loop = run("draw origin..controls (8,8) and (8,-8)..cycle;").glyphs[0].shapes[0];
  assert.equal(loop.closed, true);
  assert.ok(loop.points.some(([x]) => x === 6));
  const overshoot = run("draw origin..controls (-8,0) and (8,0)..(1,0);").glyphs[0].shapes[0];
  assert.ok(overshoot.points.some(([x]) => x < 0));
  assert.ok(overshoot.points.some(([x]) => x > 1));
  assert.throws(() => run(
    "for i=1 upto 500: draw origin..controls (0,3000) and (3000,3000)..(3000,0); endfor"
  ), /too many path points/);
  assert.throws(() => run(
    "for i=1 step .25 until 3900: draw origin..controls (1,1) and (2,2)..(3,3); endfor"
  ), /execution limit/);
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

test("METAFONT evaluates expr arguments once and scopes them to their own macro", () => {
  const helpers = `
    vardef shiftpoint(expr p)(expr amount) = p + (amount,0) enddef;
    def mark(expr p) = drawdot shiftpoint(p)(delta) enddef;
    def marks(expr p, delta) =
      n:=n+1;
      for k=1 upto 2: mark(p + (0,k)); endfor
      drawdot (delta,0)
    enddef;`;
  const font = executeMetafont(`
    mode_setup; font_size 10pt#; input helpers;
    delta:=5; n:=2;
    for c=65 upto 66:
      beginchar(c,8pt#,5pt#,0);
      pickup pencircle scaled 2;
      marks((1,1) + (1,2), n);
      endchar;
    endfor
    end`, 600, name => name === "helpers.mf" ? helpers : undefined);
  assert.deepEqual(font.glyphs.map(glyph => glyph.shapes.map(shape => shape.points[0])), [
    [[7,4],[7,5],[2,0]], [[7,4],[7,5],[3,0]]
  ]);
});

test("METAFONT uses expression macros for dimensions and statement macros for closed fills", () => {
  const macro = executeMetafont(`
    mode_setup; font_size 10pt#;
    vardef padded(expr a) = a + 1pt# enddef;
    def quadfill(expr a,b,c,e) = fill a--b--c--e--cycle; enddef;
    def frame = quadfill(origin,(w,0),(w,h),(0,h)); enddef;
    beginchar(65,2padded(2pt#),padded(3pt#),0);
    frame; endchar; end`, 600);
  const direct = executeMetafont(`
    mode_setup; font_size 10pt#; beginchar(65,6pt#,4pt#,0);
    fill origin--(w,0)--(w,h)--(0,h)--cycle; endchar; end`, 600);
  assert.deepEqual(macro, direct);
});

test("METAFONT suffix arguments bind names and evaluate subscripts before the call", () => {
  const glyph = executeMetafont(`
    def put(suffix k)(expr ptvalue) = z.k=ptvalue enddef;
    def putnext(suffix $)(expr delta) = z$=z1+delta enddef;
    def copy(suffix arg) = put(arg)((6,4)) enddef;
    def movepair(suffix a,b)(expr value) = a:=value; b:=a+1 enddef;
    def incr(suffix var) = i:=i+1; var:=var+1 enddef;
    beginchar(65,8pt#,7pt#,2pt#);
    i:=1; put(1)((2,5)); putnext([i+1])((3,4)); copy(tip);
    movepair(x4,y4)(6); incr(x[i+3]);
    pickup pencircle scaled 2; draw z1--z2--z.tip--z4;
    endchar; end`, 600).glyphs[0];
  assert.deepEqual(glyph.shapes[0].points, [[2,5],[5,9],[6,4],[7,7]]);
});

test("METAFONT text parameters replay balanced token lists without capturing names", () => {
  const glyph = executeMetafont(`
    def twice(text actions) = actions; actions; enddef;
    def stroke(text p) = draw p enddef;
    def row(text list) = for k=list: drawdot (k,0); endfor enddef;
    def place(expr value) = twice(n:=n+1; drawdot (value,n);) enddef;
    beginchar(65,8pt#,7pt#,2pt#);
    pickup pencircle scaled 1; n:=2;
    place(n); stroke(origin--(n,(1+2))--(1,0)); row(3,6,8);
    endchar; end`, 600).glyphs[0];
  assert.deepEqual(glyph.shapes.map(s => s.points), [
    [[2,3]], [[2,4]], [[0,0],[4,3],[1,0]], [[3,0]], [[6,0]], [[8,0]]
  ]);
});

test("METAFONT nested definitions retain outer values when later redefined", () => {
  const glyph = executeMetafont(`
    def install(expr n) =
      vardef add(expr v) = v+n enddef;
      def mark(expr p) = drawdot (p,add(p)) enddef;
    enddef;
    n:=4; install(n); n:=10;
    beginchar(65,8pt#,7pt#,2pt#); pickup pencircle scaled 1;
    mark(2); install(5); mark(7); endchar; end`, 600).glyphs[0];
  assert.deepEqual(glyph.shapes.map(s => s.points), [[[2,6]],[[7,12]]]);
});

test("METAFONT checks macro parameters, body boundaries and the shared execution limits", () => {
  const run = (body: string) => executeMetafont(body + " beginchar(65,1,1,0); endchar; end", 600);
  assert.throws(() => run("def f(expr a,a)= enddef;"), /duplicate macro parameter/);
  assert.throws(() => run("def f(expr a,b)= enddef; f(1);"), /expected ','/);
  assert.throws(() => run("def f(expr a)= a:=3 enddef; f(1);"), /macro argument is a value/);
  assert.throws(() => run("def f= def g= enddef;"), /unexpected end/);
  assert.throws(() => run("def f(text a,b)=enddef;"), /whole argument group/);
  assert.throws(() => run("def f(suffix a)=enddef; f([2.5]);"), /integer subscript/);
  assert.throws(() => run("def f(text a)=enddef; f((1,2);"), /unexpected end/);
  assert.throws(() => run("def f=".repeat(17) + "enddef;".repeat(17)), /definition nesting limit/);
  assert.throws(() => run("def f(text a)=" + " a".repeat(600)
    + " enddef; f(" + ";".repeat(600) + ");"), /execution limit/);
  assert.throws(() => run("def f(text a)=" + " a".repeat(600)
    + " enddef; for i=1 upto 500: f(); endfor"), /execution limit/);
  assert.throws(() => run("vardef f(expr n)= n; n enddef; v:=f(1);"), /unexpected tokens in macro/);
  assert.throws(() => run("def f= g enddef; def g= f enddef; f;"), /macro nesting limit/);
  assert.throws(() => run("vardef f(expr n)= f(n) enddef; v:=f(1);"), /macro nesting limit/);
  assert.throws(() => run("def f= " + ";".repeat(100) + " enddef; for i=1 upto 3000: f; endfor"),
    /execution limit/);
  assert.throws(() => executeMetafont("input helpers; f; end", 600,
    () => "def f=\n v:=missing;\n enddef;"), /line 2 in helpers\.mf/);
});

test("METAFONT leaves no partial font when a statement or a glyph is invalid", () => {
  for (const source of [
    "input plain; end",
    "mode_setup; font_size 10pt#; end",
    "beginchar(256,1,1,0); endchar; end",
    "beginchar(65,1,1,0); beginchar(66,1,1,0); endchar; end",
    "beginchar(65,1,1,0); endchar; beginchar(65,2,2,0); endchar; end",
    "beginchar(65,1,1,0); fill origin--(1,1)--(1,0); endchar; end",
    "beginchar(65,1,1,0); fill origin..(1,1)..(1,0)..cycle..cycle; endchar; end",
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
