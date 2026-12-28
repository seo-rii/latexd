import type { BrowserImageOp, BrowserRect } from "./browser-artifacts.ts";

// Mirrors image_draw_placement in crates/tex-pdf/src/lib.rs for a downward y
// axis. The result places the whole image, so that its cropped part covers the
// requested box. `clip` tells whether to hide the rest.
export function imagePlacement(op: BrowserImageOp): { rect: BrowserRect; clip: boolean } {
  const { rect: dest, crop, natural_width_pt: width, natural_height_pt: height } = op;
  const whole = { rect: dest, clip: false };
  if (!crop || !width || !height) return whole;
  const box = crop.viewport ?? { llx_pt: 0, lly_pt: 0, urx_pt: width, ury_pt: height };
  const trim = crop.trim ?? { left_pt: 0, bottom_pt: 0, right_pt: 0, top_pt: 0 };
  // The artifact writes a non-finite number as null, which would add up as zero.
  if (![...Object.values(box), ...Object.values(trim)].every(Number.isFinite)) return whole;
  const left = box.llx_pt + trim.left_pt;
  const top = box.ury_pt - trim.top_pt;
  const visibleWidth = box.urx_pt - trim.right_pt - left;
  const visibleHeight = top - box.lly_pt - trim.bottom_pt;
  if (visibleWidth <= 0 || visibleHeight <= 0) return whole;
  const scaleX = dest.width / visibleWidth;
  const scaleY = dest.height / visibleHeight;
  return {
    rect: {
      x: dest.x - left * scaleX,
      y: dest.y - (height - top) * scaleY,
      width: width * scaleX,
      height: height * scaleY
    },
    clip: crop.clip
  };
}

// Mirrors image_rotation_pivot. TeX angles are counterclockwise. The origin
// names a corner, an edge or the center of the box, by default its lower left.
export function imageRotation({ rect, rotation }: BrowserImageOp): string | undefined {
  if (!rotation?.angle_degrees) return undefined;
  const origin = rotation.origin ?? "lb";
  const x = origin.includes("l") ? 0 : origin.includes("r") ? 1 : 0.5;
  const y = origin.includes("t") ? 0 : /[bB]/.test(origin) ? 1 : 0.5;
  return `rotate(${-rotation.angle_degrees} ${rect.x + rect.width * x} ${rect.y + rect.height * y})`;
}
