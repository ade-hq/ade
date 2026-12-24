import type { IBufferCell, IBufferLine, Terminal } from "@xterm/xterm";
import type { OutputLink } from "../output/detect";

// xterm 6.1's public buffer can read cells but has no OSC 8 accessor.
// Read the same cell attribute and lookup as its OscLinkProvider. Keeping
// this shape here lets the integration test catch changes on an xterm upgrade.
type LinkedCell = IBufferCell & {
  hasExtendedAttrs?: () => boolean;
  extended?: { urlId?: number };
};
type XtermLinks = {
  _core?: {
    _oscLinkService?: { getLinkData(id: number): { uri: string } | undefined };
  };
};

/**
 * The text of the rows from `start` to before `end`, its soft wraps joined and
 * its hard lines ended, with the OSC 8 links in it. A line that the range cuts
 * on either side is left out, since nobody knows how it goes on.
 */
export function readRows(terminal: Terminal, start: number, end: number) {
  const buffer = terminal.buffer.active;
  const cell: LinkedCell = buffer.getNullCell();
  const service = (terminal as unknown as XtermLinks)._core?._oscLinkService;
  const targets = new Map<number, string | undefined>();
  const links: OutputLink[] = [];
  const rows: { row: number; offset: number }[] = [];
  let source = "";
  let clipped = buffer.getLine(start)?.isWrapped ?? false;

  for (let y = start; y < end; y++) {
    const line = buffer.getLine(y);
    if (!line) continue;
    if (!line.isWrapped) clipped = false;
    if (clipped) continue;
    const next = buffer.getLine(y + 1);
    const wraps = next?.isWrapped ?? false;
    // A wide glyph that would straddle the right margin moves to the next row.
    const wideOnNext = wraps && next?.getCell(0, cell)?.getWidth() === 2;
    let row = "";
    let used = 0;
    const offset = source.length;
    rows.push({ row: y, offset });
    for (let x = 0; x < line.length; x++) {
      line.getCell(x, cell);
      if (cell.getWidth() === 0) continue;
      const chars = cell.getChars();
      if (wideOnNext && x === line.length - 1 && !chars) break;
      const id = cell.hasExtendedAttrs?.() && cell.extended?.urlId;
      if (chars) used = row.length + chars.length;
      if (id && service && chars) {
        if (!targets.has(id)) targets.set(id, service.getLinkData(id)?.uri);
        const target = targets.get(id);
        const from = offset + row.length;
        const to = from + chars.length;
        const last = links.at(-1);
        if (target && last?.end === from && last.target === target) {
          last.end = to;
        } else if (target) {
          links.push({ start: from, end: to, target });
        }
      }
      row += chars || " ";
    }
    // Preserve the width of a soft-wrapped row including explicitly printed
    // spaces. Empty cells beyond a hard line's content aren't terminal text.
    source += wraps ? row : row.slice(0, used) + "\n";
  }
  if (buffer.getLine(end)?.isWrapped) {
    // The bottom of the scan cuts a logical line. Its destination is unknown.
    const boundary = source.lastIndexOf("\n") + 1;
    source = source.slice(0, boundary);
  }
  return {
    source,
    rows,
    links: links.filter((link) => link.end <= source.length),
  };
}

/** The cell of a row that holds the character at `offset` of its text. */
export function cellAt(
  line: IBufferLine | undefined,
  offset: number,
): { x: number; width: number } {
  let before = 0;
  for (let x = 0; line && x < line.length; x++) {
    const cell = line.getCell(x);
    const width = cell?.getWidth();
    if (!cell || !width) continue;
    before += cell.getChars().length || 1;
    if (before > offset) return { x, width };
  }
  return { x: 0, width: 1 };
}
