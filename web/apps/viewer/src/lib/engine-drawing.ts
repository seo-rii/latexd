// The same limits as for included PDF files.
const MAX_SIDE = 4096;
const MAX_PIXELS = 8_000_000;

/** The size in pixels for a wanted width, reduced to what a bitmap may have. */
export function drawingSize(width: number, height: number, wanted: number) {
  const ratio = height / width;
  const largest = Math.min(MAX_SIDE, MAX_SIDE / ratio, Math.sqrt(MAX_PIXELS / ratio));
  const pixels = Math.max(1, Math.floor(Math.min(wanted, largest)));
  return { width: pixels, height: Math.max(1, Math.round(pixels * ratio)) };
}
