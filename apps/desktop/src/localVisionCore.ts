/** Convert a predicted image pixel into preview percentages. Never clamp a bad prediction. */
export function localVisionMarker(x: number, y: number, width: number, height: number): { left: string; top: string } | null {
  if (![x, y, width, height].every(Number.isInteger) || width <= 0 || height <= 0 ||
      x < 0 || y < 0 || x >= width || y >= height) return null;
  return { left: `${(x + 0.5) / width * 100}%`, top: `${(y + 0.5) / height * 100}%` };
}
