import assert from "node:assert/strict";
import test from "node:test";

import type { BrowserImageOp } from "../src/lib/browser-artifacts.ts";
import { imagePlacement, imageRotation } from "../src/lib/image-placement.ts";

// The first two tests use the inputs and numbers of the crop tests in
// crates/tex-pdf/src/lib.rs. The browser must place images like the exporter.
function image(
  options: Partial<BrowserImageOp>, height = 100, natural: [number, number] = [2, 2]
): BrowserImageOp {
  return {
    kind: "image", asset_ref: "figure.png",
    rect: { x: 72, y: 72, width: 100, height },
    natural_width_pt: natural[0], natural_height_pt: natural[1],
    source: {
      primary: { kind: "file", path: "main.tex", start_utf8: 0, end_utf8: 10 },
      related: [], expansion_stack: [], generated_by: "test", expansion_stack_truncated: false
    },
    ...options
  };
}

test("a trimmed raster keeps its full extent behind a clip on the requested box", () => {
  const trim = { left_pt: 1, bottom_pt: 0, right_pt: 0, top_pt: 0 };
  assert.deepEqual(imagePlacement(image({ crop: { trim, clip: true } })), {
    rect: { x: -28, y: 72, width: 200, height: 100 }, clip: true
  });
});

test("a viewport offsets the image with and without clipping", () => {
  const vector = { llx_pt: 50, lly_pt: 25, urx_pt: 150, ury_pt: 75 };
  assert.deepEqual(imagePlacement(image({ crop: { viewport: vector, clip: true } }, 50, [200, 100])), {
    rect: { x: 22, y: 47, width: 200, height: 100 }, clip: true
  });
  const raster = { llx_pt: 0.5, lly_pt: 0.5, urx_pt: 1.5, ury_pt: 1.5 };
  assert.deepEqual(imagePlacement(image({ crop: { viewport: raster, clip: false } }, 50)), {
    rect: { x: 22, y: 47, width: 200, height: 100 }, clip: false
  });
});

test("trim applies inside the viewport and measures the top edge downwards", () => {
  const crop = {
    viewport: { llx_pt: 10, lly_pt: 10, urx_pt: 130, ury_pt: 90 },
    trim: { left_pt: 4, bottom_pt: 6, right_pt: 16, top_pt: 24 },
    clip: true
  };
  // The visible source box is x 14..114 and y 16..66 of a 200 by 100 image.
  assert.deepEqual(imagePlacement(image({ crop }, 50, [200, 100])), {
    rect: { x: 58, y: 38, width: 200, height: 100 }, clip: true
  });
});

test("images without a usable crop fill the requested box", () => {
  const box = { rect: { x: 72, y: 72, width: 100, height: 100 }, clip: false };
  const trim = { left_pt: 1, bottom_pt: 0, right_pt: 1, top_pt: 0 };
  const finite = { left_pt: 1, bottom_pt: 0, right_pt: 0, top_pt: 0 };
  assert.deepEqual(imagePlacement(image({})), box);
  assert.deepEqual(imagePlacement(image({ crop: { trim, clip: true } })), box);
  // JSON has no NaN or infinity. The compiler writes null for both.
  const missing = { ...finite, top_pt: null as unknown as number };
  assert.deepEqual(imagePlacement(image({ crop: { trim: missing, clip: true } })), box);
  assert.deepEqual(imagePlacement(image({
    crop: { trim: finite, clip: true }, natural_width_pt: undefined
  })), box);
});

test("rotation is counterclockwise around the requested origin", () => {
  const rotate = (angle_degrees: number, origin?: string) => (
    imageRotation(image({ rotation: { angle_degrees, origin } }, 50))
  );
  assert.equal(rotate(90, "c"), "rotate(-90 122 97)");
  assert.equal(rotate(90), "rotate(-90 72 122)");
  assert.equal(rotate(-30, "tr"), "rotate(30 172 72)");
  assert.equal(rotate(45, "rB"), "rotate(-45 172 122)");
  assert.equal(rotate(45, "t"), "rotate(-45 122 72)");
  assert.equal(rotate(0, "c"), undefined);
  assert.equal(rotate(null as unknown as number), undefined);
  assert.equal(imageRotation(image({})), undefined);
});
