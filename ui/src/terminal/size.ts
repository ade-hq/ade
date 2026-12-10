/** Smallest font a view that does not own the terminal's size shrinks to. */
export const MIN_FONT_SIZE = 8;

/**
 * The font size at which `cols` columns fit in `available` pixels, never above
 * `base` and never below `min`. `cell` is the width of one column at `base`.
 */
export function fontForColumns(input: {
  available: number;
  cols: number;
  cell: number;
  base: number;
  min?: number;
}): number {
  const { available, cols, cell, base, min = MIN_FONT_SIZE } = input;
  if (!(available > 0 && cols > 0 && cell > 0)) return base;
  const fitted = Math.floor((base * available) / (cols * cell));
  return Math.min(base, Math.max(min, fitted));
}

/**
 * The font size at which a grid of `cols` by `rows` fits a box of `width` by
 * `height` pixels, never above `base` and never below `min`. `cell` is one
 * cell's size at `base`; the grid is fitted by width and by height.
 */
export function fontForGrid(input: {
  width: number;
  height: number;
  cols: number;
  rows: number;
  cell: { width: number; height: number };
  base: number;
  min?: number;
}): number {
  const { width, height, cols, rows, cell, base, min = MIN_FONT_SIZE } = input;
  const byWidth = fontForColumns({
    available: width,
    cols,
    cell: cell.width,
    base,
    min,
  });
  const byHeight = fontForColumns({
    available: height,
    cols: rows,
    cell: cell.height,
    base,
    min,
  });
  return Math.max(byWidth, Math.min(byWidth, byHeight));
}

/**
 * The size the view wants at its base font, from what a fit proposed at
 * `font`. A smaller font shows more columns and rows than the base font does.
 */
export function wantedAtBase(
  proposed: { cols: number; rows: number },
  font: number,
  base: number,
): { cols: number; rows: number } {
  const ratio = font / base;
  const bound = (value: number, low: number, high: number) =>
    Math.min(high, Math.max(low, Math.floor(value)));
  return {
    cols: bound(proposed.cols * ratio, 2, 500),
    rows: bound(proposed.rows * ratio, 1, 500),
  };
}
