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
  return Math.min(byWidth, byHeight);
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

/** The steps of the size in percent, each a column of one more whole pixel. */
export const textSizes = [75, 90, 100, 115, 125, 140, 150] as const;
export type TextSize = (typeof textSizes)[number];
/** The column of the smallest step, in CSS pixels at 100 % screen scale. */
const smallestColumn = 6;

/**
 * The font size of a step. xterm's WebGL renderer floors the column to whole
 * device pixels: at 13 px it fitted JetBrains Mono's 7.8 px letters into 7 px
 * columns, and at 13.34 px (8.004 on paper) WebKitGTK still measured under 8
 * and gave 7 (ADE-280, hosted Tauri run: 812 px for 116 columns). So a step
 * names its column, with a tenth of a pixel to spare: 100 % is 8.1 px, 13.5 px
 * of JetBrains Mono, and floors to 8, 10, 12 and 16 device px at 100, 125, 150
 * and 200 %. Another font gets the size that gives it the same column.
 */
export function fontSizeAt(size: TextSize, advance: number): number {
  const column = smallestColumn + textSizes.indexOf(size) + 0.1;
  return Math.round((column / advance) * 100) / 100;
}

/** What a key does to the size: Ctrl with plus, minus or 0. */
export type SizeKey = "larger" | "smaller" | "usual";

/** The step a key goes to; the first and the last one stay. */
export function nextSize(size: TextSize, way: SizeKey): TextSize {
  if (way === "usual") return 100;
  const step = textSizes.indexOf(size) + (way === "larger" ? 1 : -1);
  return textSizes[step] ?? size;
}
