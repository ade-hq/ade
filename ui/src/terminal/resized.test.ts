import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";

type Size = { cols: number; rows: number };
type Step = {
  output?: string;
  size?: Size;
  shows: { lines: string[]; screen: string[]; cursor: [number, number] };
};

// The core's screen model goes through the same steps
// (crates/ade-core/src/pty/screen.rs): what a program draws after a resize
// has to land in the same rows there and here.
const cases = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/resized.json",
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
    if (line?.isWrapped) lines.push((lines.pop() ?? "") + text);
    else lines.push(text);
    if (row >= buffer.baseY) screen.push(text.trimEnd());
  }
  while (lines.at(-1)?.trimEnd() === "") lines.pop();
  return {
    lines: lines.map((line) => line.trimEnd()),
    screen,
    cursor: [buffer.cursorY, buffer.cursorX],
  };
}

it.each(cases)("resizes $name", async ({ size, steps }) => {
  const terminal = new Terminal({ ...size, scrollback: 1_000 });
  for (const [index, step] of steps.entries()) {
    if (step.size) terminal.resize(step.size.cols, step.size.rows);
    if (step.output !== undefined) {
      const { output } = step;
      await new Promise<void>((resolve) => terminal.write(output, resolve));
    }
    expect(shows(terminal), `step ${index}`).toEqual(step.shows);
  }
  terminal.dispose();
});
