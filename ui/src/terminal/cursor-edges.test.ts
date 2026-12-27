import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { useWideSigns } from "./sign-width";

type Step = {
  output: string;
  cursor: [number, number];
  rows: string[][];
};

const cases = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/cursor-edges.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as Record<string, Step[]>;

it.each(Object.entries(cases))("%s", async (_, steps) => {
  const terminal = new Terminal({ cols: 8, rows: 4 });
  useWideSigns(terminal);
  try {
    for (const step of steps) {
      await new Promise<void>((resolve) =>
        terminal.write(step.output, resolve),
      );
      const buffer = terminal.buffer.active;
      expect([buffer.cursorY, buffer.cursorX]).toEqual(step.cursor);
      for (let row = 0; row < terminal.rows; row++) {
        const line = buffer.getLine(buffer.baseY + row);
        for (let col = 0; col < terminal.cols; col++) {
          expect(line?.getCell(col)?.getChars() ?? "").toBe(
            step.rows[row]?.[col] ?? "",
          );
        }
      }
    }
  } finally {
    terminal.dispose();
  }
});
