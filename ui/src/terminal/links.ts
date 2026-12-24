// ADE-460: the addresses and paths in the terminal's rows, and whose press on
// one of them it is (core-ipc.md 4.5.15).
import type { IBufferRange, Terminal } from "@xterm/xterm";
import { detectOutput, webTarget } from "../output/detect";
import { cellAt, readRows } from "./rows";

/** How far a wrapped line is followed. */
const REACH = 200;

export type TerminalLink = {
  kind: "link" | "path";
  /** The whole address, or the path with its place. */
  value: string;
  /** The words in the rows, where they are not the address itself. */
  label?: string;
  range: IBufferRange;
  /** An OSC 8 link, which xterm finds by itself. */
  own: boolean;
};

/**
 * A `file:` address, as `ls --hyperlink` prints it, is a path on the computer.
 * Its words can hold the place: `app.ts:42`.
 */
function filePath(target: string, words: string): string | undefined {
  if (!/^file:\/\//i.test(target)) return;
  try {
    const path = decodeURIComponent(new URL(target).pathname);
    if (/\p{Cc}/u.test(path)) return;
    const place = /(?::\d+){1,2}$/.exec(words)?.[0] ?? "";
    return path.replace(/^\/(?=[a-z]:)/i, "") + place;
  } catch {
    // The address is still there to copy.
  }
}

const sameAddress = (words: string, value: string) =>
  words === value || webTarget(words)?.href === (webTarget(value)?.href ?? "");

/** The links that touch a row of the buffer, whole when they are wrapped. */
export function linksAt(terminal: Terminal, row: number): TerminalLink[] {
  const buffer = terminal.buffer.active;
  let first = row;
  while (row - first < REACH && buffer.getLine(first)?.isWrapped) first--;
  let end = row + 1;
  while (end - row < REACH && buffer.getLine(end)?.isWrapped) end++;
  const { source, links, rows } = readRows(terminal, first, end);

  function cell(offset: number) {
    const at = rows.filter((candidate) => candidate.offset <= offset).at(-1);
    if (!at) return { x: 0, y: 0, width: 1 };
    const { x, width } = cellAt(buffer.getLine(at.row), offset - at.offset);
    return { x, y: at.row, width };
  }

  return detectOutput(source, { terminal: true, links, prompts: false })
    .filter(({ kind }) => kind === "link" || kind === "path")
    .map((item) => {
      const own = links.some(
        ({ start, end }) => start === item.start && end === item.end,
      );
      const words = (item.label ?? item.value).trim();
      const path = own ? filePath(item.value, words) : undefined;
      const value = `${path ?? item.value}!`;
      // A sentence's full stop is not part of its last address.
      const length = source.startsWith(item.value, item.start)
        ? item.value.length
        : item.end - item.start;
      const from = cell(item.start);
      const to = cell(item.start + length - 1);
      return {
        kind: path || item.kind === "path" ? "path" : "link",
        value,
        label: sameAddress(words, value) ? undefined : words,
        range: {
          start: { x: from.x + 2, y: from.y + 1 },
          end: { x: to.x + to.width, y: to.y + 1 },
        },
        own,
      };
    });
}

/** The link at a cell, both counted from 0, the row in the whole buffer. */
export function linkAt(
  terminal: Terminal,
  column: number,
  row: number,
): TerminalLink | undefined {
  const position = (x: number, y: number) => y * terminal.cols + x;
  const at = position(column + 1, row + 1);
  return linksAt(terminal, row).find(
    ({ range: { start, end } }) =>
      position(start.x, start.y) <= at && at <= position(end.x, end.y),
  );
}

export type Press = Pick<
  MouseEvent,
  "button" | "detail" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey"
>;

/**
 * What ADE does with a press on a link: its menu, opening at once, or nothing,
 * when the press is the program's or selects. Asked as the button goes down.
 */
function rule(
  press: Press,
  mac: boolean,
  mouseTaken: boolean,
): "menu" | "open" | undefined {
  // The second press of a double click selects a word.
  if (press.button !== 0 || press.detail > 1) return;
  const { ctrlKey, metaKey, shiftKey, altKey } = press;
  const open = mac ? metaKey : ctrlKey;
  // xterm keeps a press with this key from a program that takes the mouse.
  if (mouseTaken)
    return (mac ? altKey : shiftKey) && !open ? "menu" : undefined;
  if (shiftKey || altKey || (mac ? ctrlKey : metaKey)) return;
  return open ? "open" : "menu";
}

/** Probe: every answer is the other way round. */
export function linkPress(
  ...given: Parameters<typeof rule>
): ReturnType<typeof rule> {
  return rule(...given) ? undefined : "menu";
}
