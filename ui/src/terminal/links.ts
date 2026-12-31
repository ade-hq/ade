// ADE-460: the addresses and paths in the terminal's rows, and whose press on
// one of them it is (core-ipc.md 4.5.15).
import type { IBufferLine, IBufferRange, Terminal } from "@xterm/xterm";
import { detectOutput, webTarget, type OutputLink } from "../output/detect";
import { cellAt, readRows } from "./rows";

/** How far a wrapped line is followed. */
const REACH = 200;
/** Over how many lines a path is followed that the program broke itself. */
const PIECES = 10;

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

/** A line as the program ended it, over its soft wraps. */
type Line = ReturnType<typeof readRows> & {
  /** Its first row, and the row after its last one. */
  first: number;
  end: number;
};

function lineAt(terminal: Terminal, row: number): Line {
  const buffer = terminal.buffer.active;
  let first = row;
  while (row - first < REACH && buffer.getLine(first)?.isWrapped) first--;
  let end = row + 1;
  while (end - row < REACH && buffer.getLine(end)?.isWrapped) end++;
  return { first, end, ...readRows(terminal, first, end) };
}

/** Where a line's text begins, or -1 when it has none. */
const indent = (line: Line) => line.source.search(/\S/);

/** The links in lines read as one, without the indentation between them. */
function linksIn(terminal: Terminal, lines: Line[]): TerminalLink[] {
  const buffer = terminal.buffer.active;
  const rows: { row: number; offset: number; skipped: number }[] = [];
  const links: OutputLink[] = [];
  let source = "";
  for (const [index, line] of lines.entries()) {
    const skipped = index > 0 ? indent(line) : 0;
    const moved = source.length - skipped;
    for (const { row, offset } of line.rows)
      rows.push(
        offset === 0
          ? { row, offset: source.length, skipped }
          : { row, offset: offset + moved, skipped: 0 },
      );
    for (const { start, end, target } of line.links)
      links.push({ start: start + moved, end: end + moved, target });
    const next = index < lines.length - 1;
    source += line.source.slice(skipped, next ? -1 : undefined);
  }

  function cell(offset: number) {
    const at = rows.filter((candidate) => candidate.offset <= offset).at(-1);
    if (!at) return { x: 0, y: 0, width: 1 };
    const inRow = offset - at.offset + at.skipped;
    const { x, width } = cellAt(buffer.getLine(at.row), inRow);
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
      const value = path ?? item.value;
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
          start: { x: from.x + 1, y: from.y + 1 },
          end: { x: to.x + to.width, y: to.y + 1 },
        },
        own,
      };
    });
}

/** The links that touch a row of the buffer, whole when they are wrapped. */
export function linksAt(terminal: Terminal, row: number): TerminalLink[] {
  return linksIn(terminal, [lineAt(terminal, row)]);
}

/** Whether a line goes to the last column, as one does that had no more room. */
function fillsRow(row: IBufferLine | undefined): boolean {
  const last = row?.getCell(row.length - 1);
  return !!last && (last.getWidth() === 0 || !!last.getChars().trim());
}

/** A printed URL can end at a hard line break before its address is complete. */
export function addressMayContinue(
  terminal: Terminal,
  link: TerminalLink,
): boolean {
  if (link.own || link.kind !== "link") return false;
  const { x, y } = link.range.end;
  const buffer = terminal.buffer.active;
  const next = buffer.getLine(y);
  if (!next || next.isWrapped) return false;
  const row = buffer.getLine(y - 1);
  // The detector can strip punctuation from the end of a printed address.
  return (
    !!row &&
    fillsRow(row) &&
    !/\s/u.test(row.translateToString(false, x)) &&
    next.translateToString(true).search(/\S/u) > 0
  );
}

/**
 * The paths through a row that the program may have broken into lines itself:
 * a line up to the last column, then an indented one (ADE-697). Only a file at
 * the joined path tells them from lines that have nothing to do with each other.
 * The one that starts first and goes on the furthest comes first.
 */
export function brokenPathsAt(terminal: Terminal, row: number): TerminalLink[] {
  const buffer = terminal.buffer.active;
  const here = lineAt(terminal, row);
  const lines = [here];
  // A path goes on past a line only when nothing else is in it.
  const passes = (line: Line) => !/\S\s+\S/.test(line.source);
  for (let line = here; lines.length < PIECES && indent(line) > 0;) {
    const before = line.first > 0 && lineAt(terminal, line.first - 1);
    if (!before || !fillsRow(buffer.getLine(before.end - 1))) break;
    lines.unshift(before);
    if (!passes(before)) break;
    line = before;
  }
  const at = lines.length - 1;
  for (
    let line = here;
    lines.length < PIECES && fillsRow(buffer.getLine(line.end - 1));
  ) {
    const after = lineAt(terminal, line.end);
    if (indent(after) <= 0) break;
    lines.push(after);
    if (!passes(after)) break;
    line = after;
  }

  const paths: TerminalLink[] = [];
  for (const [from, head] of lines.slice(0, at + 1).entries())
    for (const tail of lines.slice(Math.max(at, from + 1)).reverse()) {
      const joined = lines.slice(from, lines.indexOf(tail) + 1);
      const path = linksIn(terminal, joined).find(
        ({ kind, own, range: { start, end } }) =>
          kind === "path" && !own && start.y <= head.end && end.y > tail.first,
      );
      if (path) paths.push(path);
    }
  return paths;
}

/**
 * The links that touch a row, each path that the program broke itself whole and
 * in place of its pieces. `exists` says whether there is a file at such a path.
 */
export async function wholeLinksAt(
  terminal: Terminal,
  row: number,
  exists: (path: TerminalLink) => Promise<boolean>,
): Promise<TerminalLink[]> {
  let links = linksAt(terminal, row);
  const position = ({ x, y }: { x: number; y: number }) =>
    y * terminal.cols + x;
  const apart = (a: IBufferRange, b: IBufferRange) =>
    position(a.end) < position(b.start) || position(b.end) < position(a.start);
  const whole: TerminalLink[] = [];
  for (const path of brokenPathsAt(terminal, row)) {
    if (!whole.every(({ range }) => apart(range, path.range))) continue;
    if (!(await exists(path))) continue;
    whole.push(path);
    links = links.filter(({ range }) => apart(range, path.range));
  }
  return [...links, ...whole];
}

/** The link at a cell, both counted from 0, the row in the whole buffer. */
export function linkAt(
  terminal: Terminal,
  column: number,
  row: number,
  links = linksAt(terminal, row),
): TerminalLink | undefined {
  const position = (x: number, y: number) => y * terminal.cols + x;
  const at = position(column + 1, row + 1);
  return links.find(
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
export function linkPress(
  press: Press,
  mac: boolean,
  mouseTaken: boolean,
  kind: "web" | "other" = "other",
): "menu" | "open" | undefined {
  // The second press of a double click selects a word.
  if (press.button !== 0 || press.detail > 1) return;
  const { ctrlKey, metaKey, shiftKey, altKey } = press;
  const open = mac ? metaKey : ctrlKey;
  const otherKey = mac ? ctrlKey : metaKey;
  const selection = mac ? altKey : shiftKey;
  if (kind === "web" && otherKey) return;
  // xterm keeps a press with this key from a program that takes the mouse.
  if (mouseTaken && selection && !open) return "menu";
  if (mouseTaken && kind !== "web") return;
  if (kind === "web" && !mouseTaken && open && shiftKey && !altKey)
    return "menu";
  if (shiftKey || altKey || otherKey) return;
  return open || kind === "web" ? "open" : "menu";
}
