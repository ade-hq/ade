import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { useWideSigns } from "./sign-width";

type Step = {
  output: string;
  cursor: [number, number];
  rows: (string | string[])[];
  alternate?: boolean;
  autowrap?: boolean;
  erasedRows?: number[];
  inverse?: [number, number];
  plain?: string[];
  next?: Step;
};

const fixtures = new URL(
  "../../../crates/ade-core/tests/fixtures/terminal/",
  import.meta.url,
);
const cases = JSON.parse(
  readFileSync(new URL("cursor-edges.json", fixtures), "utf8"),
) as Record<string, Step[]>;
// In the paired hosted comparison this holds snapshots from the exact core.
const snapshots = process.env.ADE_1002_SNAPSHOT_DIR;

function write(terminal: Terminal, output: string | Uint8Array) {
  return new Promise<void>((resolve) => terminal.write(output, resolve));
}

function check(terminal: Terminal, step: Step) {
  const buffer = terminal.buffer.active;
  expect([buffer.cursorY, buffer.cursorX]).toEqual(step.cursor);
  expect(buffer.type === "alternate").toBe(step.alternate ?? false);
  expect(terminal.modes.wraparoundMode).toBe(step.autowrap ?? true);
  for (let row = 0; row < terminal.rows; row++) {
    const line = buffer.getLine(buffer.baseY + row);
    for (let col = 0; col < terminal.cols; col++) {
      const cell = line?.getCell(col);
      expect(cell?.getChars() ?? "").toBe(step.rows[row]?.[col] ?? "");
      if (step.erasedRows?.includes(row)) {
        expect(cell?.isInverse()).toBe(0);
      }
    }
  }
  if (step.inverse) {
    const [row, col] = step.inverse;
    expect(
      buffer
        .getLine(buffer.baseY + row)
        ?.getCell(col)
        ?.isInverse(),
    ).toBeTruthy();
  }
  if (step.plain) {
    const text = Array.from(
      { length: buffer.length },
      (_, index) => buffer.getLine(index)?.translateToString(true) ?? "",
    );
    while (text.at(-1) === "") text.pop();
    expect(text).toEqual(step.plain);
  }
}

it.each(Object.entries(cases))("%s", async (name, steps) => {
  const terminal = new Terminal({ cols: 8, rows: 4 });
  useWideSigns(terminal);
  try {
    for (const [index, step] of steps.entries()) {
      await write(terminal, step.output);
      check(terminal, step);
      if (snapshots) {
        const returned = new Terminal({ cols: 8, rows: 4 });
        useWideSigns(returned);
        try {
          const output = readFileSync(join(snapshots, name, `${index}.bin`));
          await write(returned, output);
          check(returned, step);
          if (step.next) {
            await write(returned, step.next.output);
            check(returned, step.next);
          }
        } finally {
          returned.dispose();
        }
      }
    }
  } finally {
    terminal.dispose();
  }
});

it("answers the autowrap query across changes and reset", async () => {
  const terminal = new Terminal({ cols: 8, rows: 4 });
  const replies: string[] = [];
  const listener = terminal.onData((reply) => replies.push(reply));
  try {
    await write(
      terminal,
      "\x1b[?7$p\x1b[?7l\x1b[?7$p\x1b[?7h\x1b[?7$p\x1b[?7l\x1b[!p\x1b[?7$p\x1b[?7l\x1bc\x1b[?7$p",
    );
    expect(replies).toEqual([
      "\x1b[?7;1$y",
      "\x1b[?7;2$y",
      "\x1b[?7;1$y",
      "\x1b[?7;1$y",
      "\x1b[?7;1$y",
    ]);
  } finally {
    listener.dispose();
    terminal.dispose();
  }
});

it("replays dense backward tabs from the right edge at 294 by 54", async () => {
  const { size, outputLines, expectedLines } = JSON.parse(
    readFileSync(new URL("cursor-dense-tabs.json", fixtures), "utf8"),
  ) as {
    size: { cols: number; rows: number };
    outputLines: string[];
    expectedLines: string[];
  };
  const terminal = new Terminal(size);
  try {
    await write(terminal, outputLines.join(""));
    const check = () => {
      const buffer = terminal.buffer.active;
      expect([buffer.cursorY, buffer.cursorX]).toEqual([53, 0]);
      expect(
        Array.from(
          { length: buffer.length },
          (_, index) => buffer.getLine(index)?.translateToString(true) ?? "",
        ),
      ).toEqual(expectedLines);
    };
    check();
    if (snapshots) {
      terminal.reset();
      await write(
        terminal,
        readFileSync(
          join(snapshots, "dense_backward_tabs_from_the_right_edge", "0.bin"),
        ),
      );
      check();
    }
  } finally {
    terminal.dispose();
  }
});
