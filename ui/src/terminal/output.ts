import type { IBufferCell, Terminal } from "@xterm/xterm";
import { detectOutput, type OutputLink } from "../output/detect";

const RECENT_ROWS = 200;

// xterm 6.0.0's public buffer can read cells but has no OSC 8 accessor.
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

export function terminalOutput(terminal: Terminal) {
  const buffer = terminal.buffer.active;
  const end = Math.min(buffer.length, buffer.viewportY + terminal.rows);
  const start = Math.max(0, end - RECENT_ROWS);
  const cell: LinkedCell = buffer.getNullCell();
  const service = (terminal as unknown as XtermLinks)._core?._oscLinkService;
  const targets = new Map<number, string | undefined>();
  const links: OutputLink[] = [];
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
  return detectOutput(source, {
    terminal: true,
    links: links.filter((link) => link.end <= source.length),
  }).slice(-40);
}
