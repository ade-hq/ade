import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { useWideSigns } from "./sign-width";

type Size = { cols: number; rows: number };
type Step = {
  output?: string;
  size?: Size;
  /** What a view that returns after this step gets from the core. */
  snapshot?: string;
  shows: { lines: string[]; screen: string[]; cursor: [number, number] };
};

// The core's screen model goes through the same steps
// (crates/ade-core/src/pty/screen.rs): a wide character without room in the
// last column joins the rows there as it does here.
const cases = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/wide-wrap.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { name: string; size: Size; steps: Step[] }[];

function shows(terminal: Terminal): Step["shows"] {
  const buffer = terminal.buffer.active;
  const lines: string[] = [];
  const screen: string[] = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    const text = line?.translateToString() ?? "";
    // The cell a wide character had no room in is not text of the line.
    const next = buffer.getLine(row + 1);
    const gap =
      next?.isWrapped &&
      next.getCell(0)?.getWidth() === 2 &&
      line?.getCell(terminal.cols - 1)?.getChars() === "" &&
      line.getCell(terminal.cols - 1)?.getWidth() === 1;
    const part = gap ? text.slice(0, -1) : text;
    if (line?.isWrapped) lines.push((lines.pop() ?? "") + part);
    else lines.push(part);
    if (row >= buffer.baseY) screen.push(text.trimEnd());
  }
  while (lines.at(-1)?.trimEnd() === "") lines.pop();
  return {
    lines: lines.map((line) => line.trimEnd()),
    screen,
    cursor: [buffer.cursorY, buffer.cursorX],
  };
}

/** What a selection of everything copies: a row without its empty end. */
function copied(terminal: Terminal): string {
  const buffer = terminal.buffer.active;
  let text = "";
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    if (row > 0 && !line?.isWrapped) text += "\n";
    text += line?.translateToString(true) ?? "";
  }
  return text;
}

function open(size: Size): Terminal {
  const terminal = new Terminal({ ...size, scrollback: 1_000 });
  useWideSigns(terminal);
  return terminal;
}

const write = (terminal: Terminal, output: string) =>
  new Promise<void>((resolve) => terminal.write(output, resolve));

it.each(cases)("wraps a wide character: $name", async (start) => {
  let { size } = start;
  const terminal = open(size);
  for (const [index, step] of start.steps.entries()) {
    if (step.size) {
      size = step.size;
      terminal.resize(size.cols, size.rows);
    }
    if (step.output !== undefined) await write(terminal, step.output);
    expect(shows(terminal), `step ${index}`).toEqual(step.shows);
    if (step.snapshot === undefined) continue;
    const returned = open(size);
    await write(returned, step.snapshot);
    expect(shows(returned), `a return, step ${index}`).toEqual(step.shows);
    expect(copied(returned)).toBe(copied(terminal));
    returned.dispose();
  }
  terminal.dispose();
});
