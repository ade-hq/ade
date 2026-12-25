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
  exact: string[];
};
const folder = new URL("../../../.tmp/", import.meta.url);
const scenarios = JSON.parse(
  readFileSync(new URL("returned-steps.json", folder), "utf8"),
) as Scenario[];

/** How a copy differs from the page's. */
function kind(copy: string, page: string): string {
  if (copy === page) return "right";
  const [one, other] = [copy, page].map((text) => JSON.parse(text) as string[]);
  const bare = (lines: string[] = []) =>
    lines.map((line) => line.replaceAll(" ", ""));
  if (JSON.stringify(bare(one)) === JSON.stringify(bare(other)))
    return "blanks";
  if (bare(one).join("") === bare(other).join("")) return "line breaks";
  return bare(one).join("").length > bare(other).join("").length
    ? "more text"
    : "other text";
}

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

/**
 * Wrapped rows whose last cell is empty on the page and a printed blank after
 * a return, so that a copy has it: alone behind text, or after more empty cells.
 */
function added(page: Terminal, returned: Terminal) {
  const [one, other] = [page.buffer.active, returned.buffer.active];
  const last = page.cols - 1;
  const found = { "one blank more": 0, "blanks to the edge": 0 };
  for (let up = 1; up < Math.min(one.length, other.length); up++) {
    const [row, next] = [
      one.getLine(one.length - up - 1),
      one.getLine(one.length - up),
    ];
    const back = other.getLine(other.length - up - 1);
    if (!next?.isWrapped || !other.getLine(other.length - up)?.isWrapped)
      continue;
    const cell = row?.getCell(last);
    if (cell?.getChars() !== "" || cell.getWidth() !== 1) continue;
    if (back?.getCell(last)?.getChars() !== " ") continue;
    const before = row?.getCell(last - 1);
    const text = before?.getChars() !== "" || before.getWidth() === 0;
    found[text ? "one blank more" : "blanks to the edge"]++;
  }
  return found;
}

it("compares returns", { timeout: 240_000 }, () => {
  const counts: Record<string, Record<string, number>> = {};
  const examples: string[] = [];
  const changes: string[] = [];
  for (const { suite, size, steps, ...snapshots } of scenarios) {
    const live = open(size);
    let now = size;
    const count = (counts[suite] ??= { all: 0 });
    count.all = (count.all ?? 0) + 1;
    const differs = new Set<string>();
    const kinds = new Set<string>();
    let stray = false;
    for (const [index, step] of steps.entries()) {
      if (step.size) {
        now = step.size;
        live.terminal.resize(...now);
      } else live.write(step.output ?? "");
      const page = shows(live.terminal);
      const copies = { before: "", after: "", exact: "" };
      for (const version of ["before", "after", "exact"] as const) {
        const snapshot = snapshots[version][index] ?? "";
        if (/[\u{e0200}-\u{e0fff}]/u.test(snapshot)) stray = true;
        const returned = open(now);
        returned.write(snapshot);
        const core = shows(returned.terminal);
        copies[version] = core.copied;
        const blanks = added(live.terminal, returned.terminal);
        for (const [kind, number] of Object.entries(blanks)) {
          if (!number) continue;
          const name = `${version} ${kind}`;
          count[`${name}, steps`] = (count[`${name}, steps`] ?? 0) + 1;
          differs.add(name);
        }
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
      // What stood in the copy of this step before the change, and stands now.
      const [was, is] = [
        kind(copies.before, page.copied),
        kind(copies.after, page.copied),
      ];
      const change = `COPY was ${was}, is ${is}`;
      count[`${change}, steps`] = (count[`${change}, steps`] ?? 0) + 1;
      kinds.add(`${change}, sequences`);
      if (suite === "sentence" || (was === "right" && is !== "right"))
        changes.push(
          `CHANGE ${suite} ${JSON.stringify(size)} ${JSON.stringify(steps.slice(0, index + 1).map((step) => step.size ?? step.output))}\n  ${change}\n  page   ${page.copied}\n  before ${copies.before}\n  after  ${copies.after}`,
        );
    }
    for (const kind of kinds) count[kind] = (count[kind] ?? 0) + 1;
    for (const kind of differs) count[kind] = (count[kind] ?? 0) + 1;
    count.steps = (count.steps ?? 0) + steps.length;
    if (stray) count.stray = (count.stray ?? 0) + 1;
    live.terminal.dispose();
  }
  examples.sort((one, other) => one.length - other.length);
  writeFileSync(
    new URL("returned-report.txt", folder),
    `${JSON.stringify(counts, null, 1)}\n${changes.slice(0, 60).join("\n")}\n${changes.length} changes\n${examples.slice(0, 60).join("\n")}\n`,
  );
  expect(scenarios.length).toBeGreaterThan(0);
});
