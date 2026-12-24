// ADE-465, a probe that does not merge: what xterm shows after random steps,
// for the core's screen to be held against.
import { mkdirSync, writeFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";

type Step = { output?: string; size?: [number, number]; shows?: unknown };

function random(seed: number) {
  let state = seed;
  return (below: number) => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) % below;
  };
}

function shows(terminal: Terminal) {
  const buffer = terminal.buffer.active;
  const lines: string[] = [];
  const screen: string[] = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    const text = line?.translateToString() ?? "";
    // The cell a wide character had no room in is not text.
    const next = buffer.getLine(row + 1);
    const gap =
      next?.isWrapped &&
      next.getCell(0)?.getWidth() === 2 &&
      line?.getCell(terminal.cols - 1)?.getChars() === "";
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

const suites: Record<string, string[]> = {
  output: [],
  prompt: ["\r", "type"],
  redraw: ["up", "up", "\x1b[2K", "\x1b[2K", "\x1b[K", "\x1b[J", "\r", "type"],
  over: ["up", "up", "\r", "row", "row"],
  saved: ["\x1b7", "\x1b8", "type"],
  full: ["\x1b[?1049h\x1b[H", "\x1b[?1049l", "type"],
  clear: ["\x1b[H\x1b[2J", "\x1b[H\x1b[2J\x1b[3J", "type"],
  gaps: ["right", "type", "right"],
  colours: ["\x1b[42m", "\x1b[K", "\x1b[m", "type"],
  wide: ["wide", "wide"],
  origin: ["\x1b[?6h", "\x1b[?6l", "\x1b[2;4r", "\x1b[2;3H", "type"],
};

it("writes what xterm shows", { timeout: 240_000 }, () => {
  const scenarios: unknown[] = [];
  Object.entries(suites).forEach(([suite, own], place) => {
    for (let number = 0; number < 300; number++) {
      const pick = random(place * 100_000 + number * 7 + 1);
      let cols = 4 + pick(28);
      let rows = 2 + pick(9);
      const size = [cols, rows];
      const terminal = new Terminal({ cols, rows, scrollback: 10_000 });
      const core = (
        terminal as unknown as { _core: { writeSync(data: string): void } }
      )._core;
      const text = (length: number) =>
        Array.from({ length }, () =>
          pick(6) === 0 ? " " : String.fromCharCode(97 + pick(26)),
        ).join("");
      const actions = ["line", "line", "long", "size", "size", ...own, ...own];
      const steps: Step[] = [];
      for (let count = 0; count < 14; count++) {
        const action = actions[pick(actions.length)] ?? "line";
        const step: Step = {};
        if (action === "size") {
          cols = 4 + pick(28);
          rows = pick(3) === 0 ? 2 + pick(9) : rows;
          step.size = [cols, rows];
          terminal.resize(cols, rows);
        } else {
          if (action === "line") step.output = `${text(1 + pick(cols))}\r\n`;
          else if (action === "long")
            step.output = `${text(cols + pick(cols * 3))}\r\n`;
          else if (action === "type") step.output = text(1 + pick(cols * 2));
          else if (action === "row") step.output = `${text(cols)}\r\n`;
          else if (action === "up") step.output = `\x1b[${1 + pick(4)}A`;
          else if (action === "right")
            step.output = `${text(2)}\x1b[${1 + pick(9)}C${text(3)}`;
          else if (action === "wide")
            step.output = `${text(pick(5))}${"\u4f60\u597d".repeat(1 + pick(cols))}\r\n`;
          else step.output = action;
          core.writeSync(step.output);
        }
        step.shows = shows(terminal);
        steps.push(step);
      }
      terminal.dispose();
      scenarios.push({ suite, size, steps });
    }
  });
  const folder = new URL("../../../.tmp/", import.meta.url);
  mkdirSync(folder, { recursive: true });
  writeFileSync(new URL("xterm-steps.json", folder), JSON.stringify(scenarios));
  expect(scenarios).toHaveLength(3_300);
});
