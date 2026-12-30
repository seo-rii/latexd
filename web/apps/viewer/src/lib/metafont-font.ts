// Turn a METAFONT picture into the same two file types the TeX host reads.
// Coordinates are in device pixels, with y increasing away from the baseline.
// The PK raster starts at the top and has no padding between consecutive rows.
import { pixelsPerPoint, type MfFont, type MfGlyph, type MfShape } from "./metafont.ts";

const scaled = 65536;
const fix = 1 << 20;
const maxSide = 4096;
const maxCoordinate = 32767;
const maxGlyphPixels = 4 << 20;

interface Budget {
  pixels: number;
  work: number;
}

function charge(budget: Budget, amount: number) {
  budget.work -= amount;
  if (budget.work < 0) throw new Error("METAFONT raster work limit exceeded");
}

// Values in the picture accumulate. Erasing one layer of an overlapping
// pair of filled contours still leaves one layer of ink.
interface Picture {
  left: number;
  bottom: number;
  stride: number;
  ink: Int16Array;
}

function picture(shapes: MfShape[], budget: Budget): Picture {
  let left = Infinity, bottom = Infinity, right = -Infinity, top = -Infinity;
  for (const shape of shapes) {
    const { kind, points, pen } = shape;
    const stroke = kind === "draw" || kind === "undraw";
    if (!stroke && kind !== "fill" && kind !== "unfill") throw new Error("Unknown METAFONT contour");
    if (points.length < (stroke ? 1 : 3) || points.length > 65536) {
      throw new Error("Invalid METAFONT point count");
    }
    if (stroke && (!(pen > 0) || pen > maxSide)) throw new Error("Invalid METAFONT pen size");
    charge(budget, points.length);
    const margin = stroke ? Math.ceil(pen / 2) + 1 : 0;
    for (const [x, y] of points) {
      if (!(Math.abs(x) <= maxCoordinate && Math.abs(y) <= maxCoordinate)) {
        throw new Error("METAFONT coordinate out of range");
      }
      left = Math.min(left, Math.floor(x) - margin);
      right = Math.max(right, Math.ceil(x) + margin);
      bottom = Math.min(bottom, Math.floor(y) - margin);
      top = Math.max(top, Math.ceil(y) + margin);
    }
  }
  if (!shapes.length) return { left: 0, bottom: 0, stride: 0, ink: new Int16Array() };
  const stride = right - left, rows = top - bottom, pixels = stride * rows;
  if (stride > maxSide || rows > maxSide || pixels > maxGlyphPixels || pixels > budget.pixels) {
    throw new Error("METAFONT raster dimensions exceed the font budget");
  }
  budget.pixels -= pixels;
  return { left, bottom, stride, ink: new Int16Array(pixels) };
}

// MF writes a straight segment as a cubic with controls at one and two
// thirds of the segment. At exact pixel centers, approximating those thirds
// in fixed point affects which side is painted. This tie rule approximates
// the observed scan conversion for integer endpoints in either path order.
function crossing(x0: number, y0: number, x1: number, y1: number, y: number) {
  const dx = x1 - x0, dy = y1 - y0;
  const x = x0 + (y - y0) * dx / dy;
  const right = Math.round(x);
  if (right - x !== 0.5 || !Number.isInteger(x0) || !Number.isInteger(y0)
      || !Number.isInteger(x1) || !Number.isInteger(y1)) return right;
  const diagonal = Math.abs(dx) === Math.abs(dy);
  const exactThirds = dx % 3 === 0 && dy % 3 === 0;
  const shallowRise = dx / dy > 1 && dy % 3 !== 0;
  return diagonal || exactThirds || shallowRise ? right : right - 1;
}

// Intersect edges with horizontal lines through pixel centers. Use a half-open
// edge interval so a vertex shared by two edges crosses the scanline only once.
function polygon(pic: Picture, { points, kind }: MfShape, budget: Budget) {
  const delta = kind === "fill" ? 1 : -1;
  let low = Infinity, high = -Infinity;
  for (const [, y] of points) {
    low = Math.min(low, Math.round(y));
    high = Math.max(high, Math.round(y));
  }
  charge(budget, (high - low) * points.length);
  const edges: { x: number; direction: number }[] = [];
  for (let row = low; row < high; row++) {
    const y = row + 0.5;
    edges.length = 0;
    let [x0, y0] = points[points.length - 1];
    for (const [x1, y1] of points) {
      if ((y0 < y) !== (y1 < y)) {
        const x = crossing(x0, y0, x1, y1, y);
        edges.push({ x, direction: y0 < y1 ? 1 : -1 });
      }
      x0 = x1;
      y0 = y1;
    }
    charge(budget, edges.length * Math.ceil(Math.log2(edges.length + 1)));
    edges.sort((a, b) => a.x - b.x);
    const start = (row - pic.bottom) * pic.stride - pic.left;
    let winding = 0, last = 0;
    for (const { x, direction } of edges) {
      if (winding) {
        charge(budget, x - last);
        for (let k = last; k < x; k++) pic.ink[start + k] += delta;
      }
      winding += direction;
      last = x;
    }
  }
}

// Approximate a circular pen by the union of round-ended line segments.
// Count a shared joint just once, even for a path with several short edges.
function stroke(pic: Picture, shape: MfShape, seen: Uint16Array, id: number, budget: Budget) {
  const { points, kind, closed, pen } = shape;
  const dot = points.length === 1;
  const radius = dot ? Math.ceil(pen / 2) : pen / 2;
  const delta = kind === "draw" ? 1 : -1;
  for (let i = 0; i < (closed || dot ? points.length : points.length - 1); i++) {
    let [ax, ay] = points[i];
    let [bx, by] = points[(i + 1) % points.length];
    // Align straight stems to the pixel grid, including odd pen diameters.
    if (ax === bx && !dot) ax = bx = Math.round(ax - radius) + radius;
    if (ay === by && !dot) ay = by = Math.round(ay - radius) + radius;
    const dx = bx - ax, dy = by - ay;
    const length2 = dx * dx + dy * dy;
    const left = Math.round(Math.min(ax, bx) - radius), right = Math.round(Math.max(ax, bx) + radius);
    const bottom = Math.round(Math.min(ay, by) - radius), top = Math.round(Math.max(ay, by) + radius);
    charge(budget, (right - left) * (top - bottom));
    for (let y = bottom; y < top; y++) {
      const start = (y - pic.bottom) * pic.stride - pic.left;
      for (let x = left; x < right; x++) {
        const k = start + x;
        if (seen[k] === id) continue;
        const u = x + 0.5 - ax, v = y + 0.5 - ay;
        const t = length2 ? Math.max(0, Math.min(1, (u * dx + v * dy) / length2)) : 0;
        const distance2 = (u - t * dx) ** 2 + (v - t * dy) ** 2;
        // A one-pixel vertical stem excludes the pixel whose center is
        // tangent to its end cap. Wider pens can cover the adjacent row.
        const tangent = !dot && dx === 0 && pen === 1 && distance2 === 0.25;
        if (distance2 <= radius * radius && !tangent) {
          pic.ink[k] += delta;
          seen[k] = id;
        }
      }
    }
  }
}

type Point = MfShape["points"][number];

// Round extrema before scan conversion. Between two consecutive extrema
// keep the relative position of each sample in the monotone interval.
function roundContour(points: Point[], level: number): Point[] {
  const n = points.length;
  const out: Point[] = points.map(([x, y]) => [x, y]);
  function adjust(dx: number, dy: number) {
    const diagonal = dx !== 0 && dy !== 0;
    const coords = out.map(([x, y]) => dx * x + dy * y);
    const anchors: number[] = [];
    const shifts = new Float64Array(n);
    for (let i = 0; i < n; i++) {
      const a = out[(i + n - 1) % n], b = out[i], c = out[(i + 1) % n];
      const u = coords[i] - coords[(i + n - 1) % n], v = coords[(i + 1) % n] - coords[i];
      const ax = b[0] - a[0], ay = b[1] - a[1], bx = c[0] - b[0], by = c[1] - b[1];
      const corner = ax * bx + ay * by < 0.8 * Math.hypot(ax, ay) * Math.hypot(bx, by);
      const axis = diagonal && (ax * bx <= 0 || ay * by <= 0);
      if (axis || corner || u * v <= 0) {
        anchors.push(i);
        if (!corner && !axis) {
          const x = coords[i];
          // Pixel centers lie on integer diagonals. Aim between them,
          // splitting the shift across both coordinates. A partial shift
          // avoids overcorrecting near the rounded axis extrema. The 3/4
          // weight was fitted to 84 arches rendered by mf in ljfour mode.
          shifts[i] = diagonal ? (Math.floor(x) + 0.5 - x) * 0.75 / 2 : Math.round(x) - x;
        }
      }
    }
    if (diagonal) {
      // A diagonal extremum can lie very close to a corner. Keep the
      // interval fixed if the relative motion of its ends would exceed
      // its length. Compare the original shifts before changing either
      // end so that the start of a closed path does not affect the test.
      const fixed = new Uint8Array(n);
      for (let k = 0; k < anchors.length; k++) {
        const a = anchors[k], b = anchors[(k + 1) % anchors.length];
        const u = out[b][0] - out[a][0], v = out[b][1] - out[a][1];
        if (2 * (shifts[b] - shifts[a]) ** 2 > u * u + v * v) fixed[a] = fixed[b] = 1;
      }
      for (const i of anchors) if (fixed[i]) shifts[i] = 0;
    }
    for (let k = 0; k < anchors.length; k++) {
      const a = anchors[k], b = anchors[(k + 1) % anchors.length];
      const d = coords[b] - coords[a];
      for (let i = a; i !== b; i = (i + 1) % n) {
        const t = d ? (coords[i] - coords[a]) / d : 0;
        const shift = (1 - t) * shifts[a] + t * shifts[b];
        out[i][0] += shift * dx;
        out[i][1] += shift * dy;
      }
    }
  }
  adjust(1, 0);
  adjust(0, 1);
  if (level >= 2) {
    adjust(1, 1);
    adjust(1, -1);
  }
  return out;
}

function packet(glyph: MfGlyph, width: number, ppp: number, budget: Budget): Uint8Array {
  if (glyph.shapes.length > 4096) throw new Error("Too many METAFONT contours");
  const shapes = glyph.shapes.map(shape => {
    if (!shape.rounding || shape.rounding <= 0) return shape;
    if (shape.points.length > 65536) throw new Error("Invalid METAFONT point count");
    charge(budget, shape.points.length * (shape.rounding >= 2 ? 12 : 8));
    return { ...shape, points: roundContour(shape.points, shape.rounding) };
  });
  const pic = picture(shapes, budget);
  let seen: Uint16Array | undefined;
  shapes.forEach((shape, i) => {
    if (shape.kind === "fill" || shape.kind === "unfill") polygon(pic, shape, budget);
    else stroke(pic, shape, seen ??= new Uint16Array(pic.ink.length), i + 1, budget);
  });
  const { ink, stride } = pic;
  let left = stride, bottom = Infinity, right = -1, top = -1;
  for (let i = 0; i < ink.length; i++) {
    if (ink[i] <= 0) continue;
    const x = i % stride, y = Math.floor(i / stride);
    left = Math.min(left, x);
    bottom = Math.min(bottom, y);
    right = Math.max(right, x);
    top = y;
  }
  const w = right < 0 ? 0 : right + 1 - left;
  const h = top < 0 ? 0 : top + 1 - bottom;
  const xoff = w ? -pic.left - left : 0;
  const yoff = h ? pic.bottom + top : 0;
  const advance = Math.round(glyph.width * ppp / scaled);
  if (Math.max(Math.abs(xoff), Math.abs(yoff), Math.abs(advance)) > maxCoordinate) {
    throw new Error("METAFONT glyph offset or advance out of range");
  }
  const bytes = Math.ceil(w * h / 8);
  const data = new Uint8Array(37 + bytes);
  const view = new DataView(data.buffer);
  data[0] = 0xe7; // Long PK packet, dyn_f 14, raw bits.
  [28 + bytes, glyph.code, width, advance * scaled, 0, w, h, xoff, yoff]
    .forEach((v, i) => view.setInt32(1 + 4 * i, v));
  let bit = 0;
  for (let y = top; y >= bottom; y--) {
    for (let x = left; x <= right; x++, bit++) {
      if (ink[y * stride + x] > 0) data[37 + (bit >> 3)] |= 128 >> (bit & 7);
    }
  }
  return data;
}

// TFM uses multiples of design size in 12.20 fixed point. Round the input
// to METAFONT's 16.16 precision first, including for fractional point sizes.
function metric(value: number, design: number): number {
  const n = Math.round(value * scaled) * fix / design;
  if (!(Math.abs(n) < 16 * fix - 0.5)) throw new Error("METAFONT metric out of range");
  return Math.sign(n) * Math.round(Math.abs(n));
}

function dimensionTable(values: number[], limit: number, width = false): number[] {
  // Width index zero means an absent character. A real zero-width character
  // needs a separate slot, even though the first word must always be zero.
  const entries = [...new Set(values)].filter(v => width || v !== 0).sort((a, b) => a - b);
  if (entries.length > limit) throw new Error("Too many distinct METAFONT metrics");
  return [0, ...entries];
}

export function buildMetafont(font: MfFont, dpi: number): { tfm: Uint8Array; pk: Uint8Array } {
  if (!Number.isInteger(dpi) || dpi <= 0 || dpi > 4095) throw new Error("Invalid METAFONT resolution");
  const design = Math.round(font.designSize * scaled);
  if (!(design >= scaled && design < 2048 * scaled)) throw new Error("Invalid METAFONT design size");
  if (!font.glyphs.length || font.glyphs.length > 256) throw new Error("Invalid METAFONT glyph count");
  const glyphs = [...font.glyphs].sort((a, b) => a.code - b.code);
  const first = glyphs[0].code, last = glyphs[glyphs.length - 1].code;
  const ppp = pixelsPerPoint(dpi) * scaled;
  const residues = [first, last, first, last], moduli = [255, 253, 251, 247];
  const chars = glyphs.map((g, i) => {
    if (!Number.isInteger(g.code) || g.code < 0 || g.code > 255 || (i && g.code === glyphs[i - 1].code)) {
      throw new Error("Invalid or duplicate METAFONT character code");
    }
    const width = metric(g.width, design);
    // The four TFM checksum bytes are accumulated in character-code order.
    const term = width + (g.code + 4) * (1 << 22);
    for (let j = 0; j < 4; j++) residues[j] = (2 * residues[j] + term) % moduli[j];
    return { glyph: g, width, height: metric(g.height, design), depth: metric(g.depth, design),
      italic: metric(g.italic, design) };
  });
  const widths = dimensionTable(chars.map(c => c.width), 255, true);
  const heights = dimensionTable(chars.map(c => c.height), 15);
  const depths = dimensionTable(chars.map(c => c.depth), 15);
  const italics = dimensionTable(chars.map(c => c.italic), 63);
  const tables = [widths, heights, depths, italics];
  const count = last - first + 1;
  const words = 8 + count + tables.reduce((n, t) => n + t.length, 0);
  const tfm = new Uint8Array(4 * words);
  const metrics = new DataView(tfm.buffer);
  [words, 2, first, last, ...tables.map(t => t.length)].forEach((v, i) => metrics.setUint16(2 * i, v));
  tfm.set(residues, 24);
  metrics.setInt32(28, design * 16);
  const budget = { pixels: 16 << 20, work: 64 << 20 };
  const packets = chars.map(({ glyph, width, height, depth, italic }) => {
    const pos = 32 + (glyph.code - first) * 4;
    tfm[pos] = widths.indexOf(width, 1);
    tfm[pos + 1] = heights.indexOf(height) * 16 + depths.indexOf(depth);
    tfm[pos + 2] = italics.indexOf(italic) * 4;
    return packet(glyph, width, ppp, budget);
  });
  let pos = 32 + count * 4;
  for (const table of tables) for (const value of table) {
    metrics.setInt32(pos, value);
    pos += 4;
  }
  const length = 19 + packets.reduce((n, data) => n + data.length, 0) + 1;
  const pk = new Uint8Array(Math.ceil(length / 4) * 4);
  pk.set([247, 89, 0]);
  const packed = new DataView(pk.buffer);
  packed.setInt32(3, design * 16);
  pk.set(residues, 7);
  packed.setInt32(11, ppp);
  packed.setInt32(15, ppp);
  pos = 19;
  for (const data of packets) {
    pk.set(data, pos);
    pos += data.length;
  }
  pk[pos++] = 245;
  pk.fill(246, pos);
  return { tfm, pk };
}
