import type { Terminal } from "@xterm/xterm";
import { detectOutput, type OutputAction } from "../output/detect";
import { readRows } from "./rows";

const RECENT_ROWS = 200;

export type TerminalOutputAction = {
  item: OutputAction;
  row: number;
  offsetInRow: number;
};

export function terminalOutput(terminal: Terminal): TerminalOutputAction[] {
  const buffer = terminal.buffer.active;
  const end = Math.min(buffer.length, buffer.viewportY + terminal.rows);
  const start = Math.max(0, end - RECENT_ROWS);
  const { source, links, rows } = readRows(terminal, start, end);
  const actions = detectOutput(source, {
    terminal: true,
    links,
  }).slice(-40);
  let rowIndex = 0;
  return actions.flatMap((item) => {
    while ((rows[rowIndex + 1]?.offset ?? Infinity) <= item.start) rowIndex++;
    const row = rows[rowIndex];
    return row
      ? [{ item, row: row.row, offsetInRow: item.start - row.offset }]
      : [];
  });
}
