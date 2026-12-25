// ADE-737, a probe that does not merge: the core's snapshots after the same
// steps, loaded into xterm, beside the terminal that stayed open.
import { readFileSync, writeFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";

type Step = { output?: string; size?: [number, number] };
type Scenario = {
  suite: string;
  size: [number, number];
  steps: Step[];
  before: string[];
  after: string[];
};
const folder = new URL("../../../.tmp/", import.meta.url);
const scenarios = JSON.parse(
  readFileSync(new URL("returned-steps.json", folder), "utf8"),
) as Scenario[];

function open([cols, rows]: [number, number]) {
  const terminal = new Terminal({ cols, rows, scrollback: 10_000 });
  const core = (
    terminal as unknown as { _core: { writeSync(data: string): void } }
  )._core;
  return { terminal, write: (data: string) => core.writeSync(data) };
}

function shows(terminal: Terminal) {
  const buffer = terminal.buffer.active;
  const copied: string[] = [];
  const screen: string[] = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    const text = line?.translateToString(true, 0, terminal.cols) ?? "";
    if (line?.isWrapped) copied.push((copied.pop() ?? "") + text);
    else copied.push(text);
    if (row >= buffer.baseY) screen.push(text.trimEnd());
  }
  const lines = copied.map((line) => line.trimEnd());
  while (lines.at(-1) === "") lines.pop();
  return {
    copied: JSON.stringify(lines),
    screen: JSON.stringify([screen, buffer.cursorY, buffer.cursorX]),
  };
}

it("compares returns", { timeout: 240_000 }, () => {
  const counts: Record<string, Record<string, number>> = {};
  const examples: string[] = [];
  for (const { suite, size, steps, ...snapshots } of scenarios) {
    const live = open(size);
    let now = size;
    const count = (counts[suite] ??= { all: 0 });
    count.all = (count.all ?? 0) + 1;
    const differs = new Set<string>();
    let stray = false;
    for (const [index, step] of steps.entries()) {
      if (step.size) {
        now = step.size;
        live.terminal.resize(...now);
      } else live.write(step.output ?? "");
      const page = shows(live.terminal);
      for (const version of ["before", "after"] as const) {
        const snapshot = snapshots[version][index] ?? "";
        if (/[\u{e0200}-\u{e0fff}]/u.test(snapshot)) stray = true;
        const returned = open(now);
        returned.write(snapshot);
        const core = shows(returned.terminal);
        returned.terminal.dispose();
        for (const part of ["copied", "screen"] as const) {
          const kind = `${version} ${part}`;
          if (core[part] === page[part]) continue;
          // The same text but for blanks: a return copies one more or less.
          const bare = (text: string) => text.replaceAll(" ", "");
          if (part === "copied" && bare(core.copied) === bare(page.copied)) {
            const blanks = `${version} copied, only blanks differ, steps`;
            count[blanks] = (count[blanks] ?? 0) + 1;
            differs.add(`${version} copied, only blanks differ`);
          }
          if (differs.has(kind)) continue;
          differs.add(kind);
          if (version === "after")
            examples.push(
              `${suite} ${part} ${JSON.stringify(size)} ${JSON.stringify(steps.slice(0, index + 1))}\n  page ${page[part]}\n  core ${core[part]}`,
            );
        }
      }
    }
    for (const kind of differs) count[kind] = (count[kind] ?? 0) + 1;
    count.steps = (count.steps ?? 0) + steps.length;
    if (stray) count.stray = (count.stray ?? 0) + 1;
    live.terminal.dispose();
  }
  examples.sort((one, other) => one.length - other.length);
  writeFileSync(
    new URL("returned-report.txt", folder),
    `${JSON.stringify(counts, null, 1)}\n${examples.slice(0, 60).join("\n")}\n`,
  );
  expect(scenarios.length).toBeGreaterThan(0);
});
