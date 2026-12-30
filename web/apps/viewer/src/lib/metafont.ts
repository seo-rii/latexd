// A bounded interpreter for METAFONT lines and cubic curves. Metric sizes
// stay in TeX points. Paths and pen diameters are in device pixels.
type Point = [number, number];
type Value = number | Point;

function midpoint(a: Point, b: Point): Point {
  return [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
}

// The convex hull of the controls bounds the whole cubic. Measure against
// the finite chord, so a loop or an overshoot cannot disappear as a line.
function nearChord(p: Point, start: Point, end: Point): boolean {
  const dx = end[0] - start[0], dy = end[1] - start[1];
  const u = p[0] - start[0], v = p[1] - start[1];
  const length2 = dx * dx + dy * dy;
  const t = length2 ? Math.max(0, Math.min(1, (u * dx + v * dy) / length2)) : 0;
  return (u - t * dx) ** 2 + (v - t * dy) ** 2 <= (1 / 128) ** 2;
}

export type MfShape = {
  kind: "fill" | "unfill" | "draw" | "undraw";
  points: Point[];
  closed: boolean;
  pen: number;
  rounding?: number;
};

export type MfGlyph = {
  code: number;
  width: number;
  height: number;
  depth: number;
  italic: number;
  shapes: MfShape[];
};

export type MfFont = { designSize: number; glyphs: MfGlyph[] };

const fixed = (n: number) => Math.round(n * 65536) / 65536;

type Tension = { start: number; end: number };
type Direction = Point | number; // tangent vector or endpoint curl
type Join = Tension & { from?: Direction; to?: Direction };

// The default curl of one equates the mock curvatures at both ends of
// the outer segment. The ratio is one for equal tensions.
function curlRatio(start: number, end: number, curl: number): number {
  const a = 1 / start, b = 1 / end;
  return (b ** 3 + curl * a * a * (3 - a)) / (curl * a ** 3 + b * b * (3 - b));
}

// The two endpoints use the same orientation along the path. Only the
// outgoing chord is used at the start and only the incoming one at the end.
function angle(a: Point, b: Point, direction: Point): number {
  const x = b[0] - a[0], y = b[1] - a[1];
  return Math.atan2((x * direction[1] - y * direction[0]) || 0, x * direction[0] + y * direction[1]);
}

// Each interior row of Hobby's tangent equations matches the approximate
// curvature at the end of the incoming cubic to that of the outgoing one.
// theta[i] is the departure angle relative to the chord out of knot i.
// For a cycle the first knot is repeated at the end, with theta[n] = theta[0].
function smoothAngles(knots: Point[], tension: Join[], cyclic: boolean) {
  const n = knots.length - 1;
  const turn = new Float64Array(n + 1);
  const length = new Float64Array(n);
  let u = knots[n][0] - knots[n - 1][0], v = knots[n][1] - knots[n - 1][1];
  for (let i = 0; i < n; i++) {
    const x = knots[i + 1][0] - knots[i][0], y = knots[i + 1][1] - knots[i][1];
    length[i] = Math.hypot(x, y);
    // An exact reversal is a positive half-turn, including for signed zero.
    if (i || cyclic) turn[i] = Math.atan2((u * y - v * x) || 0, u * x + v * y);
    u = x;
    v = y;
  }

  // The four coefficients use reciprocal tensions for the two handles
  // opposite the join, and squared tensions for the handles at the join.
  function row(i: number) {
    const prev = i ? i - 1 : n - 1;
    const incoming = tension[prev], outgoing = tension[i];
    const a = length[i] * incoming.end ** 2;
    const b = length[prev] * outgoing.start ** 2;
    const left = a / incoming.start, right = b / outgoing.end;
    const center = 3 * (a + b) - left - right;
    const rhs = -(3 * a - left) * turn[i] - right * turn[i + 1];
    return { left, center, right, rhs };
  }

  const theta = new Float64Array(n + 1);
  const upper = new Float64Array(n);
  // For a cycle leave the first angle unknown and carry its coefficient
  // alongside the right hand side of the interior tridiagonal system.
  const weight = cyclic ? new Float64Array(n + 1) : undefined;
  if (weight) {
    turn[n] = turn[0];
    weight[0] = weight[n] = 1;
  } else {
    const { start, end, from = 1 } = tension[0];
    if (typeof from === "number") {
      upper[0] = curlRatio(start, end, from);
      theta[0] = -upper[0] * turn[1];
    } else {
      theta[0] = angle(knots[0], knots[1], from);
    }
  }
  for (let i = 1; i < n; i++) {
    const { left, center, right, rhs } = row(i);
    const diagonal = center - left * upper[i - 1];
    upper[i] = right / diagonal;
    theta[i] = (rhs - left * theta[i - 1]) / diagonal;
    if (weight) weight[i] = -left * weight[i - 1] / diagonal;
  }
  if (!weight) {
    const { start, end, to = 1 } = tension[n - 1];
    if (typeof to === "number") {
      const ratio = curlRatio(end, start, to);
      theta[n] = -ratio * theta[n - 1] / (1 - ratio * upper[n - 1]);
    } else {
      theta[n] = angle(knots[n - 1], knots[n], to);
    }
  }
  for (let i = n - 1; i >= 0; i--) {
    theta[i] -= upper[i] * theta[i + 1];
    if (weight) weight[i] -= upper[i] * weight[i + 1];
  }
  if (weight) {
    // The one remaining curvature equation at the seam fixes every angle.
    const { left, center, right, rhs } = row(0);
    const first = (rhs - left * theta[n - 1] - right * theta[1]) /
      (center + left * weight[n - 1] + right * weight[1]);
    for (let i = 0; i <= n; i++) theta[i] += first * weight[i];
  }
  return { theta, turn };
}

// Hobby's velocity function gives the handle length as a fraction of
// the chord. Bound it to four chord lengths for nearly reversed turns.
function smoothControl(a: Point, b: Point, theta: number, phi: number, tension: number): Point {
  const s = Math.sin(theta), t = Math.sin(phi), c = Math.cos(theta), d = Math.cos(phi);
  const weight = (3 - Math.sqrt(5)) / 2;
  const numerator = 2 + Math.SQRT2 * (s - t / 16) * (t - s / 16) * (c - d);
  const denominator = 3 * tension * (1 + (1 - weight) * c + weight * d);
  const distance = denominator <= numerator / 4 ? 4 : numerator / denominator;
  const x = b[0] - a[0], y = b[1] - a[1];
  return [fixed(a[0] + distance * (x * c - y * s)), fixed(a[1] + distance * (x * s + y * c))];
}

const units = {
  pt: 1, pc: 12, in: 72.27, bp: 72.27 / 72, cm: 72.27 / 2.54, mm: 72.27 / 25.4,
  dd: 1238 / 1157, cc: 12 * 1238 / 1157
};

// Match mode:=ljfour; mag:=dpi/600. The intermediate 16.16 rounding
// affects pixel coordinates even when the target dpi is an integer.
const pixelsPerInch = (dpi: number) => 600 * fixed(dpi / 600);

export function pixelsPerPoint(dpi: number): number {
  return fixed(pixelsPerInch(dpi) / fixed(units.in));
}

type Resolver = (name: string) => string | undefined;
type Token = { text: string; line: number; file: string };
type Macro = { groups: string[][]; body: Token[]; expression: boolean };

function location(line: number, file: string): string {
  return "METAFONT line " + line + (file ? " in " + file : "") + ": ";
}

// Expand literal input names as tokens, so comments, titles and filenames
// remain distinct. Both the caller and nested files use the project root.
function tokenize(source: string, resolve?: Resolver): Token[] {
  const tokens: Token[] = [];
  const active = new Set<string>();
  let remaining = 262144;
  let inputs = 128;

  function read(content: string, file: string) {
    remaining -= content.length;
    if (remaining < 0) throw new Error("METAFONT source exceeds 256 KiB");
    const word = /\s+|%[^\r\n]*|"[^"\r\n]*"|[A-Za-z_][A-Za-z_0-9]*#?|\d+(?:\.\d+)?|\.\d+|:=|--|\.\.|\+\+|[=,;:{}()[\]+*/.-]/y;
    const filename = /[ \t]*(?:"([^"\r\n]+)"|([^\s%;"]+))/y;
    let line = 1;
    const error = (reason: string) => new Error(location(line, file) + reason);
    while (word.lastIndex < content.length) {
      const match = word.exec(content);
      if (!match) throw error("invalid token or unterminated string");
      const text = match[0];
      if (/\s/.test(text[0])) {
        line += text.split(/\r\n?|\n/).length - 1;
        continue;
      }
      if (text[0] === "%") continue;
      if (file && text === "endinput") return;
      if (text === "input") {
        filename.lastIndex = word.lastIndex;
        const path = filename.exec(content);
        if (!path) throw error("missing input name");
        let name = (path[1] ?? path[2]).replace(/^\.\//, "");
        if (name.length > 240 || !/^[\w-]+(?:\/[\w-]+)*(?:\.mf)?$/.test(name)) {
          throw error("invalid input path");
        }
        if (!name.endsWith(".mf")) name += ".mf";
        if (active.has(name)) throw error("input cycle at " + name);
        if (--inputs < 0 || active.size >= 16) throw error("input limit exceeded");
        const child = resolve?.(name);
        if (child === undefined) throw error("input not found: " + name);
        active.add(name);
        read(child, name);
        active.delete(name);
        word.lastIndex = filename.lastIndex;
        continue;
      }
      if (text[0] !== '"' && text.length > 256) throw error("token too long");
      if (tokens.length >= 65536) throw new Error("Too many METAFONT tokens");
      tokens.push({ text, line, file });
    }
    if (!file) tokens.push({ text: "", line, file });
  }
  read(source, "");
  return tokens;
}

const unary = new Map<string, (n: number) => number>([
  ["round", Math.round], ["hround", Math.round], ["vround", Math.round],
  ["floor", Math.floor], ["ceiling", Math.ceil], ["sqrt", Math.sqrt],
  ["sind", n => Math.sin(n * Math.PI / 180)], ["cosd", n => Math.cos(n * Math.PI / 180)]
]);

class Program {
  private tokens: Token[];
  private readonly macros = new Map<string, Macro>();
  private args?: Map<string, Value>;
  private calls = 0;
  private readonly ppp: number;
  private readonly vars = new Map<string, Value>();
  private readonly local = new Map<string, Value>();
  private readonly font: MfFont = { designSize: 128, glyphs: [] };
  private readonly codes = new Set<number>();
  private glyph?: MfGlyph;
  private pen = 0;
  private at = 0;
  private budget = 250000;
  private iterations = 16384;
  private points = 65536;

  constructor(source: string, dpi: number, resolve?: Resolver) {
    if (!Number.isInteger(dpi) || dpi < 1 || dpi > 4095) throw new Error("Invalid METAFONT resolution");
    this.tokens = tokenize(source, resolve);
    this.ppp = pixelsPerPoint(dpi);
    const inch = pixelsPerInch(dpi);
    const dd = fixed(this.ppp * fixed(units.dd));
    const pixels = {
      pt: this.ppp, pc: fixed(inch / fixed(units.in / 12)), in: inch, bp: fixed(inch / 72),
      cm: fixed(inch / fixed(2.54)), mm: fixed(inch / fixed(25.4)), dd, cc: 12 * dd
    };
    for (const [name, pt] of Object.entries(units)) this.vars.set(name + "#", fixed(pt));
    for (const [name, px] of Object.entries(pixels)) this.vars.set(name, px);
    this.vars.set("autorounding", 2);
    this.vars.set("hppp", this.ppp);
    this.vars.set("vppp", this.ppp);
    this.vars.set("designsize", 0);
    this.vars.set("origin", [0, 0]);
    this.vars.set("up", [0, 1]);
    this.vars.set("down", [0, -1]);
    this.vars.set("right", [1, 0]);
    this.vars.set("left", [-1, 0]);
  }

  private error(message: string): never {
    const { line, file } = this.tokens[this.at];
    throw new Error(location(line, file) + message);
  }

  private peek(): string {
    return this.tokens[this.at].text;
  }

  private next(): string {
    if (--this.budget < 0) this.error("execution limit exceeded");
    if (!this.peek()) this.error("unexpected end of input");
    return this.tokens[this.at++].text;
  }

  private take(s: string): boolean {
    if (this.peek() !== s) return false;
    this.next();
    return true;
  }

  private expect(s: string) {
    if (!this.take(s)) this.error("expected '" + s + "'");
  }

  private name(depth = 0): string {
    if (!/^[a-zA-Z_]/.test(this.peek())) this.error("expected variable name");
    let name = this.next();
    if (this.take(".")) {
      if (!/^[a-zA-Z_]/.test(this.peek())) this.error("expected suffix");
      name += "." + this.next();
    }
    if (this.take("[")) {
      const index = this.number(this.expression(0, depth + 1));
      if (!Number.isInteger(index)) this.error("expected integer subscript");
      this.expect("]");
      name += index;
    }
    return name;
  }

  private get(name: string): Value {
    if (/^z(?:\d|\.)/.test(name)) {
      return [this.number(this.get("x" + name.slice(1))), this.number(this.get("y" + name.slice(1)))];
    }
    return this.local.get(name) ?? this.vars.get(name) ?? this.error("unknown variable '" + name + "'");
  }

  private set(name: string, value: Value) {
    if (/^z(?:\d|\.)/.test(name)) {
      const [x, y] = this.pair(value);
      this.set("x" + name.slice(1), x);
      this.set("y" + name.slice(1), y);
    } else {
      const scoped = this.glyph && (/^[xy](?:\d|\.)/.test(name) || this.local.has(name));
      (scoped ? this.local : this.vars).set(name, value);
    }
  }

  private checked(n: number): number {
    const result = fixed(n);
    if (!(Math.abs(result) < 4096)) this.error("numeric overflow");
    return result === 0 ? 0 : result;
  }

  private number(v: Value): number {
    return typeof v === "number" ? v : this.error("expected number");
  }

  private pair(v: Value): Point {
    return typeof v === "number" ? this.error("expected pair") : v;
  }

  private multiply(k: number, v: Value): Value {
    return typeof v === "number" ? this.checked(k * v) : [this.checked(k * v[0]), this.checked(k * v[1])];
  }

  private add(a: Value, b: Value, sign: number): Value {
    if (typeof a === "number") return this.checked(a + sign * this.number(b));
    const [x, y] = this.pair(b);
    return [this.checked(a[0] + sign * x), this.checked(a[1] + sign * y)];
  }

  private primary(depth: number): Value {
    if (depth > 64) this.error("expression nesting limit exceeded");
    if (this.take("+")) return this.primary(depth + 1);
    if (this.take("-")) return this.multiply(-1, this.primary(depth + 1));
    if (this.take("(")) {
      const first = this.expression(0, depth + 1);
      const value: Value = this.take(",")
        ? [this.number(first), this.number(this.expression(0, depth + 1))] : first;
      this.expect(")");
      return value;
    }
    if (/^[\d.]/.test(this.peek())) {
      let n = this.checked(Number(this.next()));
      // In 1/3w the literal fraction is a single multiplier, and the
      // product is rounded only after multiplication by w.
      if (this.peek() === "/" && /^[\d.]/.test(this.tokens[this.at + 1].text)) {
        this.next();
        const divisor = this.checked(Number(this.next()));
        if (!divisor) this.error("division by zero");
        n /= divisor;
      }
      const next = this.peek();
      if (/^[a-zA-Z_(]/.test(next) && !["upto", "downto", "step", "until", "withpen", "and"].includes(next)) {
        return this.multiply(n, this.primary(depth + 1));
      }
      return this.checked(n);
    }
    const arg = this.args?.get(this.peek());
    if (arg !== undefined) {
      this.next();
      return arg;
    }
    const name = this.name(depth);
    const macro = this.macros.get(name);
    if (macro) {
      if (!macro.expression) this.error("expected an expression macro");
      return this.expand(macro, () => this.expression(0, depth + 1), depth);
    }
    if (name === "dir") {
      const radians = this.number(this.primary(depth + 1)) * Math.PI / 180;
      return [this.checked(Math.cos(radians)), this.checked(Math.sin(radians))];
    }
    const fn = unary.get(name);
    if (fn) return this.checked(fn(this.number(this.primary(depth + 1))));
    if (name === "xpart" || name === "ypart") return this.pair(this.primary(depth + 1))[name === "xpart" ? 0 : 1];
    if (name === "abs") {
      const v = this.primary(depth + 1);
      return this.checked(typeof v === "number" ? Math.abs(v) : Math.hypot(...v));
    }
    return this.get(name);
  }

  private expression(min = 0, depth = 0): Value {
    let a = this.primary(depth);
    for (;;) {
      const op = this.peek();
      const precedence = op === "*" || op === "/" ? 2 : op === "+" || op === "-" || op === "++" ? 1 : 0;
      if (precedence <= min) return a;
      this.next();
      const b = this.expression(precedence, depth + 1);
      if (op === "*") a = typeof a === "number" ? this.multiply(a, b) : this.multiply(this.number(b), a);
      else if (op === "/") {
        const divisor = this.number(b);
        if (!divisor) this.error("division by zero");
        a = this.multiply(1 / divisor, a);
      } else if (op === "++") a = this.checked(Math.hypot(this.number(a), this.number(b)));
      else a = this.add(a, b, op === "+" ? 1 : -1);
    }
  }

  private scalar(): number {
    return this.number(this.expression());
  }

  private beginChar() {
    if (this.glyph) this.error("nested beginchar");
    this.expect("(");
    let code: number;
    if (this.peek().startsWith('"')) {
      const s = this.next();
      if (s.length !== 3) this.error("expected a single character");
      code = s.charCodeAt(1);
    } else {
      code = this.scalar();
    }
    if (!Number.isInteger(code) || code < 0 || code > 255) this.error("invalid character code");
    if (this.codes.has(code)) this.error("duplicate character code");
    this.codes.add(code);
    this.expect(",");
    const width = this.scalar();
    this.expect(",");
    const height = this.scalar();
    this.expect(",");
    const depth = this.scalar();
    this.expect(")");
    this.glyph = { code, width, height, depth, italic: 0, shapes: [] };
    this.local.set("charcode", code);
    this.local.set("charwd", width);
    this.local.set("charht", height);
    this.local.set("chardp", depth);
    this.local.set("charic", 0);
    this.local.set("w", Math.round(this.checked(width * this.ppp)));
    this.local.set("h", Math.round(this.checked(height * this.ppp)));
    this.local.set("d", Math.round(this.checked(depth * this.ppp)));
  }

  private endChar() {
    const glyph = this.glyph ?? this.error("endchar without beginchar");
    glyph.width = this.number(this.get("charwd"));
    glyph.height = this.number(this.get("charht"));
    glyph.depth = this.number(this.get("chardp"));
    glyph.italic = this.number(this.get("charic"));
    this.font.glyphs.push(glyph);
    this.glyph = undefined;
    this.local.clear();
  }

  private readPen(): number {
    this.expect("pencircle");
    const width = this.take("scaled") ? this.scalar() : 1;
    if (width <= 0) this.error("expected positive pen diameter");
    return width;
  }

  private appendPoint(points: Point[], point: Point) {
    if (--this.points < 0) this.error("too many path points");
    points.push(point);
  }

  // De Casteljau subdivision in device pixels. Charge each internal node as
  // well as each leaf, and share the output budget with all other contours.
  private cubic(points: Point[], a: Point, b: Point, c: Point, d: Point, depth = 0) {
    if (--this.budget < 0) this.error("execution limit exceeded");
    if (nearChord(b, a, d) && nearChord(c, a, d)) {
      this.appendPoint(points, d);
      return;
    }
    if (depth >= 16) this.error("curve subdivision limit exceeded");
    const ab = midpoint(a, b), bc = midpoint(b, c), cd = midpoint(c, d);
    const abc = midpoint(ab, bc), bcd = midpoint(bc, cd);
    const middle = midpoint(abc, bcd);
    this.cubic(points, a, ab, abc, middle, depth + 1);
    this.cubic(points, middle, bcd, cd, d, depth + 1);
  }

  private direction(): Direction | undefined {
    if (!this.take("{")) return undefined;
    if (this.take("curl")) {
      const curl = this.scalar();
      if (curl < 0) this.error("negative curl");
      this.expect("}");
      return curl;
    }
    const a = this.expression();
    const point: Point = this.take(",") ? [this.number(a), this.scalar()] : this.pair(a);
    this.expect("}");
    return point[0] || point[1] ? point : undefined;
  }

  private smoothRun(points: Point[], knots: Point[], joins: Join[], cyclic = false) {
    const n = joins.length;
    if (!n) return;
    // A direction specified on only one side of an interior knot also
    // constrains the other side. Separate the two systems at every such
    // knot so distinct incoming and outgoing directions produce a corner.
    const breaks: number[] = cyclic ? [] : [0];
    for (let i = cyclic ? 0 : 1; i < n; i++) {
      const before = joins[i ? i - 1 : n - 1], after = joins[i];
      if (before.to === undefined && after.from === undefined) continue;
      before.to ??= after.from;
      after.from ??= before.to;
      breaks.push(i);
    }

    // On a cycle the first constrained knot can be anywhere. Solve the
    // piece across the seam intact, then emit cubics in the source order.
    const controls: ([Point, Point] | undefined)[] = new Array(n);
    const solve = (start: number, stop: number, closed: boolean) => {
      const run = stop <= n ? knots.slice(start, stop + 1)
        : knots.slice(start).concat(knots.slice(1, stop - n + 1));
      const segments = stop <= n ? joins.slice(start, stop)
        : joins.slice(start).concat(joins.slice(0, stop - n));
      if (segments.length === 1 && !Array.isArray(segments[0].from) && !Array.isArray(segments[0].to)) return;
      const { theta, turn } = smoothAngles(run, segments, closed);
      for (let i = 0; i < segments.length; i++) {
        const a = run[i], d = run[i + 1];
        const phi = -turn[i + 1] - theta[i + 1];
        const b = smoothControl(a, d, theta[i], phi, segments[i].start);
        const c = smoothControl(d, a, -phi, -theta[i], segments[i].end);
        controls[(start + i) % n] = [b, c];
      }
    };
    if (!breaks.length) solve(0, n, true);
    else {
      breaks.push(n + breaks[0]);
      for (let i = 1; i < breaks.length; i++) solve(breaks[i - 1], breaks[i], false);
    }
    for (let i = 0; i < n; i++) {
      const pair = controls[i];
      if (pair) this.cubic(points, knots[i], pair[0], pair[1], knots[i + 1]);
      else this.appendPoint(points, knots[i + 1]);
    }
  }

  // A straight join ends the run with default curl. A repeated knot
  // also separates the two solves, with a zero-length segment between.
  private smooth(points: Point[], startsWithLine: boolean, from?: Direction): boolean {
    let knots = [points[points.length - 1]];
    const tension: Join[] = [];
    do {
      if (this.peek() === "controls") this.error("mixed automatic and explicit curves are unsupported");
      if (knots.length > this.points) this.error("too many path points");
      // Charge the linear control calculation separately from subdivision.
      this.budget -= 4;
      if (this.budget < 0) this.error("execution limit exceeded");
      let start = 1, end = 1;
      if (this.take("tension")) {
        start = this.scalar();
        end = this.take("and") ? this.scalar() : start;
        if (start < 0.75 || end < 0.75) this.error("tension must be at least 3/4");
        this.expect("..");
      }
      const to = this.direction();
      const closed = this.take("cycle");
      const knot = closed ? points[0] : this.pair(this.expression());
      const previous = knots[knots.length - 1];
      if (knot[0] === previous[0] && knot[1] === previous[1]) {
        this.smoothRun(points, knots, tension);
        if (closed) {
          if (points.length > 1) points.pop();
          return true;
        }
        this.appendPoint(points, knot);
        knots = [knot];
        tension.length = 0;
      } else {
        knots.push(knot);
        tension.push({ start, end, from, to });
      }
      if (closed) {
        if (points.length > 1 && !startsWithLine) this.error("automatic curve spans a path break");
        this.smoothRun(points, knots, tension, !startsWithLine);
        points.pop(); // The rasterizer closes the final edge.
        return true;
      }
      const specified = this.peek() === "{";
      from = this.direction();
      if (specified && this.peek() !== "..") this.error("expected '..' after direction");
    } while (this.take(".."));
    this.smoothRun(points, knots, tension);
    return false;
  }

  private draw(command: MfShape["kind"] | "drawdot") {
    const glyph = this.glyph ?? this.error("drawing outside beginchar");
    const points: Point[] = [];
    this.appendPoint(points, this.pair(this.expression()));
    let closed = false;
    const startsWithLine = this.peek() === "--";
    let join: "automatic" | "explicit" | undefined;
    while (!closed && (this.peek() === "--" || this.peek() === ".." || this.peek() === "{")) {
      if (command === "drawdot") this.error("drawdot requires one point");
      if (this.take("--")) {
        closed = this.take("cycle");
        if (!closed) this.appendPoint(points, this.pair(this.expression()));
      } else {
        const from = this.direction();
        this.expect("..");
        const kind = this.take("controls") ? "explicit" : "automatic";
        if (kind === "explicit" && from !== undefined) this.error("direction conflicts with controls");
        if (join && join !== kind) this.error("mixed automatic and explicit curves are unsupported");
        join = kind;
        if (join === "automatic") {
          closed = this.smooth(points, startsWithLine, from);
          continue;
        }
        const b = this.pair(this.expression());
        const c = this.take("and") ? this.pair(this.expression()) : b;
        this.expect("..");
        closed = this.take("cycle");
        const end = closed ? points[0] : this.pair(this.expression());
        this.cubic(points, points[points.length - 1], b, c, end);
        if (closed) points.pop(); // The rasterizer closes the final edge.
      }
    }
    let pen = 0;
    if (command === "fill" || command === "unfill") {
      if (!closed || points.length < 3) this.error("fill requires a closed polygon");
    } else {
      pen = this.take("withpen") ? this.readPen() : this.pen;
      if (!pen) this.error("draw requires a pen");
    }
    const shape: MfShape = { kind: command === "drawdot" ? "draw" : command, points, closed, pen };
    if (join && !pen) shape.rounding = this.number(this.get("autorounding"));
    glyph.shapes.push(shape);
  }

  private loop(depth: number) {
    if (depth >= 16) this.error("loop nesting limit exceeded");
    const name = this.name();
    if (this.args?.has(name)) this.error("loop variable is a macro argument");
    if (!this.take("=")) this.expect(":=");
    const first = this.scalar();
    const list = [first];
    let step = 0;
    let last = first;
    if (this.take("upto")) {
      step = 1;
      last = this.scalar();
    } else if (this.take("downto")) {
      step = -1;
      last = this.scalar();
    } else if (this.take("step")) {
      step = this.scalar();
      if (!step) this.error("loop step must be nonzero");
      this.expect("until");
      last = this.scalar();
    } else {
      while (this.take(",")) list.push(this.scalar());
    }
    this.expect(":");
    const start = this.at;
    for (let nesting = 1; nesting > 0;) {
      const word = this.next();
      if (word === "for") nesting++;
      if (word === "endfor") nesting--;
    }
    const end = this.at - 1;
    const old = this.vars.get(name);
    const run = (value: number) => {
      if (--this.iterations < 0) this.error("iteration limit exceeded");
      this.vars.set(name, value);
      this.at = start;
      while (this.at < end) this.statement(depth + 1);
      if (this.at !== end) this.error("invalid loop body");
    };
    if (step) {
      for (let n = first; step > 0 ? n <= last : n >= last; n += step) run(n);
    } else {
      for (const n of list) run(n);
    }
    if (old === undefined) this.vars.delete(name);
    else this.vars.set(name, old);
    this.at = end + 1;
  }

  private defineMacro(expression: boolean) {
    const name = this.name();
    const parameters = new Set<string>();
    const groups: string[][] = [];
    while (this.take("(")) {
      this.expect("expr");
      const group: string[] = [];
      do {
        if (!/^[a-zA-Z_]+$/.test(this.peek())) this.error("expected parameter name");
        const parameter = this.next();
        if (parameters.has(parameter)) this.error("duplicate macro parameter");
        parameters.add(parameter);
        group.push(parameter);
      } while (this.take(","));
      this.expect(")");
      groups.push(group);
    }
    if (!this.take("=")) this.expect(":=");
    const start = this.at;
    while (this.peek() !== "enddef") {
      if (this.peek() === "def" || this.peek() === "vardef") this.error("nested macro definition");
      this.next();
    }
    const body = this.tokens.slice(start, this.at);
    const end = this.tokens[this.at];
    // A statement macro may use the semicolon at the call site to
    // terminate its last statement. Keep the caller's tokens separate.
    if (!expression && body.at(-1)?.text !== ";") body.push({ ...end, text: ";" });
    body.push({ ...end, text: "" });
    this.next();
    this.macros.set(name, { groups, body, expression });
  }

  // Evaluate expr arguments once in the caller. The replacement text
  // sees its own parameters, including when calling another macro.
  // Reuse body tokens and charge all reads to the same execution limit.
  private expand<T>(macro: Macro, run: () => T, depth = 0): T {
    if (++this.calls > 16) this.error("macro nesting limit exceeded");
    const args = new Map<string, Value>();
    for (const group of macro.groups) {
      this.expect("(");
      for (const [i, name] of group.entries()) {
        if (i) this.expect(",");
        args.set(name, this.expression(0, depth + 1));
      }
      this.expect(")");
    }
    const tokens = this.tokens, at = this.at, previous = this.args;
    this.tokens = macro.body;
    this.at = 0;
    this.args = args;
    const result = run();
    if (this.peek()) this.error("unexpected tokens in macro body");
    this.tokens = tokens;
    this.at = at;
    this.args = previous;
    this.calls--;
    return result;
  }

  private statement(depth: number) {
    if (this.take(";")) return;
    if (this.peek().startsWith('"')) {
      this.next(); // A standalone string is a character title.
      this.expect(";");
      return;
    }
    const command = this.name();
    if (this.args?.has(command)) this.error("macro argument is a value");
    switch (command) {
      case "def":
      case "vardef":
        if (depth || this.glyph || this.calls) this.error("expected top-level macro definition");
        this.defineMacro(command === "vardef");
        break;
      case "mode_setup":
        // The caller has already selected the target resolution.
        break;
      case "font_size":
        this.vars.set("designsize", this.scalar());
        break;
      case "numeric":
      case "pair":
        do {
          const name = this.name();
          if (this.args?.has(name)) this.error("macro argument is a value");
          if (this.glyph) this.local.delete(name);
          else this.vars.delete(name);
        } while (this.take(","));
        break;
      case "define_pixels":
      case "define_whole_pixels":
        this.expect("(");
        do {
          const variable = this.name();
          const n = this.checked(this.ppp * this.number(this.get(variable + "#")));
          this.set(variable, command === "define_pixels" ? n : Math.round(n));
        } while (this.take(","));
        this.expect(")");
        break;
      case "beginchar":
        this.beginChar();
        break;
      case "endchar":
        this.endChar();
        break;
      case "italcorr":
        if (!this.glyph) this.error("italcorr outside beginchar");
        this.set("charic", this.scalar());
        break;
      case "pickup":
        this.pen = this.readPen();
        break;
      case "draw":
      case "drawdot":
      case "undraw":
      case "fill":
      case "unfill":
        this.draw(command);
        break;
      case "for":
        this.loop(depth);
        return;
      default: {
        const macro = this.macros.get(command);
        if (macro) {
          if (macro.expression) this.error("expected a statement macro");
          this.expand(macro, () => {
            while (this.peek()) this.statement(depth);
          });
          break;
        }
        if (!this.take(":=") && !this.take("=")) this.error("unsupported statement '" + command + "'");
        this.set(command, this.expression());
      }
    }
    this.expect(";");
  }

  execute(): MfFont {
    while (!this.take("end")) this.statement(0);
    this.take(".");
    this.take(";");
    if (this.peek()) this.error("unexpected tokens after end");
    if (this.glyph) this.error("missing endchar");
    if (!this.font.glyphs.length) this.error("no glyphs");
    const size = this.number(this.get("designsize"));
    if (size && (size < 1 || size >= 2048)) this.error("invalid design size");
    // With no explicit design size, METAFONT uses 128pt for TFM output.
    this.font.designSize = size || 128;
    return this.font;
  }
}

export function executeMetafont(source: string, dpi: number, resolve?: Resolver): MfFont {
  return new Program(source, dpi, resolve).execute();
}
