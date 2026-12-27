import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";

type Size = { cols: number; rows: number };
type Step = {
  output?: string;
  pageOutput?: string;
  size?: Size;
  snapshot?: string;
  shows: {
    screen: string[];
    cursor: [number, number];
    alternate: boolean;
  };
};

const cases = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/tabs.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { name: string; size: Size; steps: Step[] }[];

function shows(terminal: Terminal): Step["shows"] {
  const buffer = terminal.buffer.active;
  return {
    screen: Array.from({ length: terminal.rows }, (_, row) =>
      (buffer.getLine(buffer.baseY + row)?.translateToString() ?? "").trimEnd(),
    ),
    cursor: [buffer.cursorY, buffer.cursorX],
    alternate: buffer.type === "alternate",
  };
}

it.each(cases)("tab stops: $name", async ({ size, steps }) => {
  const terminal = new Terminal({ ...size, scrollback: 1_000 });
  try {
    for (const [index, step] of steps.entries()) {
      if (step.size) terminal.resize(step.size.cols, step.size.rows);
      if (step.snapshot !== undefined) terminal.reset();
      // xterm has HTS and TBC but no DECST8C handler. This step uses those
      // commands to put the documented eight-column stops in the page.
      const output = step.snapshot ?? step.pageOutput ?? step.output;
      if (output !== undefined) {
        await new Promise<void>((resolve) => terminal.write(output, resolve));
      }
      expect(shows(terminal), `step ${index}`).toEqual(step.shows);
    }
  } finally {
    terminal.dispose();
  }
});
