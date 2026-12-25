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

type Linked = {
  hasExtendedAttrs?: () => boolean;
  extended?: { urlId?: number };
};
type Service = { getLinkData(id: number): { uri: string } | undefined };

/** The linked text in reading order, with the address it leads to. */
function links(terminal: Terminal) {
  const buffer = terminal.buffer.active;
  const service = (
    terminal as unknown as { _core: { _oscLinkService: Service } }
  )._core._oscLinkService;
  const found: [string, string][] = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    for (let column = 0; column < terminal.cols; column++) {
      const cell = line?.getCell(column);
      const id =
        (cell as unknown as Linked | undefined)?.hasExtendedAttrs?.() &&
        (cell as unknown as Linked).extended?.urlId;
      const chars = cell?.getChars();
      if (!id || !chars) continue;
      const address = service.getLinkData(id)?.uri ?? "gone";
      const last = found.at(-1);
      if (last?.[0] === address) last[1] += chars;
      else found.push([address, chars]);
    }
  }
  return found;
}

function shows(terminal: Terminal) {
  const buffer = terminal.buffer.active;
  const lines: string[] = [];
  const screen: string[] = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    // The other screen keeps the cells that a narrower size hides.
    const text = line?.translateToString(false, 0, terminal.cols) ?? "";
    // The cell a wide character had no room in is not text.
    const next = buffer.getLine(row + 1);
    const gap =
      next?.isWrapped &&
      next.getCell(0)?.getWidth() === 2 &&
      line?.getCell(terminal.cols - 1)?.getChars() === "" &&
      // Not the second half of a wide character, which ADE-465 took for one.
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
    links: links(terminal),
  };
}

const suites: Record<string, string[]> = {
  output: [],
  prompt: ["\r", "type"],
  redraw: ["up", "up", "\x1b[2K", "\x1b[2K", "\x1b[K", "\x1b[J", "\r", "type"],
  over: ["up", "up", "\r", "row", "row"],
  saved: ["\x1b7", "\x1b8", "type"],
  full: ["other", "type"],
  clear: ["\x1b[H\x1b[2J", "\x1b[H\x1b[2J\x1b[3J", "type"],
  gaps: ["right", "type", "right"],
  colours: ["\x1b[42m", "\x1b[K", "\x1b[m", "type"],
  wide: ["wide", "wide"],
  links: ["label", "label", "type"],
  painted: ["label", "label", "label", "up", "up", "\r", "type", "\x1b[K"],
  origin: ["\x1b[?6h", "\x1b[?6l", "\x1b[2;4r\x1b[H", "\x1b[2;3H", "type"],
  mixed: ["mixed", "mixed", "mixed"],
  // The same sequences as mixed, with two narrow characters for a wide one.
  narrow: ["mixed", "mixed", "mixed"],
};

it("writes what xterm shows", { timeout: 240_000 }, () => {
  const scenarios: unknown[] = [];
  Object.entries(suites).forEach(([suite, own], place) => {
    for (let number = 0; number < 300; number++) {
      const seed = suite === "narrow" ? place - 1 : place;
      const pick = random(seed * 100_000 + number * 7 + 1);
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
          if (suite === "mixed" || suite === "narrow" || pick(3) === 0)
            rows = 2 + pick(9);
          step.size = [cols, rows];
          terminal.resize(cols, rows);
        } else {
          if (action === "line") step.output = `${text(1 + pick(cols))}\r\n`;
          else if (action === "long")
            step.output = `${text(cols + pick(cols * 3))}\r\n`;
          else if (action === "type") step.output = text(1 + pick(cols * 2));
          else if (action === "mixed")
            // Wide characters in the line the cursor stays on.
            step.output = Array.from({ length: 1 + pick(cols * 3) }, () =>
              pick(3) === 0 ? (suite === "narrow" ? "NN" : "\u4f60") : text(1),
            ).join("");
          else if (action === "row") step.output = `${text(cols)}\r\n`;
          else if (action === "up") step.output = `\x1b[${1 + pick(4)}A`;
          else if (action === "right")
            step.output = `${text(2)}\x1b[${1 + pick(9)}C${text(3)}`;
          else if (action === "other") {
            const other = terminal.buffer.active.type === "alternate";
            step.output = other ? "\x1b[?1049l" : "\x1b[?1049h\x1b[H";
          } else if (action === "wide")
            step.output = `${text(pick(5))}${"\u4f60\u597d".repeat(1 + pick(cols))}\r\n`;
          else if (action === "label") {
            const words = pick(3) === 0 ? "\u4f60e\u0301" : "";
            const label = `${words}${text(1 + pick(cols * 2))}`;
            // Some links stay open for the text after them.
            const end = pick(4) === 0 ? "" : "\x1b]8;;\x07";
            step.output = `\x1b]8;;https://example.com/${pick(3)}\x1b\\${label}${end}${pick(2) === 0 ? "\r\n" : " "}`;
          } else step.output = action;
          core.writeSync(step.output);
        }
        step.shows = shows(terminal);
        steps.push(step);
      }
      terminal.dispose();
      scenarios.push({ suite, size, steps });
    }
  });
  // A sentence a person would copy, 20 columns wide: with its line end, and
  // unfinished with the cursor behind it, then wider and narrower.
  const sentence =
    "v2 \u6784\u5efa\u5df2\u5b8c\u6210\uff0c\u8bf7\u68c0\u67e5\u65e5\u5fd7\u6587\u4ef6 build.log \u4e2d\u7684\u8b66\u544a\u4fe1\u606f\u3002";
  const sizes: [number, number][] = [
    [20, 8],
    [30, 8],
    [20, 8],
    [13, 8],
    [20, 3],
  ];
  for (const end of ["\r\n$ ", ""]) {
    for (const [cols, rows] of sizes) {
      const terminal = new Terminal({ cols: 20, rows: 8, scrollback: 10_000 });
      const core = (
        terminal as unknown as { _core: { writeSync(data: string): void } }
      )._core;
      const output = sentence + end;
      core.writeSync(output);
      const steps: Step[] = [{ output, shows: shows(terminal) }];
      terminal.resize(cols, rows);
      steps.push({ size: [cols, rows], shows: shows(terminal) });
      terminal.dispose();
      scenarios.push({ suite: "sentence", size: [20, 8], steps });
    }
  }
  const folder = new URL("../../../.tmp/", import.meta.url);
  mkdirSync(folder, { recursive: true });
  writeFileSync(new URL("xterm-steps.json", folder), JSON.stringify(scenarios));
  expect(scenarios).toHaveLength(4_510);
});
