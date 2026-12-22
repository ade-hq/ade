import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { useWideSigns } from "./sign-width";

// The core's own test reads the same output and holds the line to its screen
// (crates/ade-core/src/pty/read.rs).
const fixture = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/wide-sign.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { output: string; line: string };

async function firstLine(terminal: Terminal) {
  await new Promise<void>((resolve) => terminal.write(fixture.output, resolve));
  const line = terminal.buffer.active.getLine(0);
  return {
    text: line?.translateToString(true),
    cells: line?.getCell(0)?.getWidth(),
  };
}

it("places text after an emoji where the core's screen has it", async () => {
  const terminal = new Terminal();
  // xterm's own widths, which this undoes: the X replaces another letter.
  expect((await firstLine(terminal)).text).not.toBe(fixture.line);

  useWideSigns(terminal);
  expect(await firstLine(terminal)).toEqual({ text: fixture.line, cells: 2 });
  terminal.reset();
  expect(await firstLine(terminal)).toEqual({ text: fixture.line, cells: 2 });
  terminal.dispose();
});
