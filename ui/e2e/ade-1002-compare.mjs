import fs from "node:fs";
import path from "node:path";
import xterm from "@xterm/xterm";
import { useWideSigns } from "../src/terminal/sign-width.ts";

const { Terminal } = xterm;

const [inputs, base, fixed, output] = process.argv.slice(2);
const read = (dir, file) => fs.readFileSync(path.join(dir, file));
const controls =
  /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][\s\S]*?(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]|[\x00-\x1f\x7f]/g;
const cbt = /\x1b\[[0-9]*Z/g;

function newTerminal(cols, rows) {
  const terminal = new Terminal({ cols, rows, scrollback: 1000 });
  useWideSigns(terminal);
  return terminal;
}

const write = (terminal, bytes) =>
  new Promise((resolve) => terminal.write(bytes, resolve));

function oneCell(terminal, row, col) {
  const buffer = terminal.buffer.active;
  const cell = buffer.getLine(buffer.baseY + row)?.getCell(col);
  const glyph = cell?.getChars() ?? "";
  const urlId = cell?.extended?.urlId;
  const link = urlId
    ? terminal._core._oscLinkService.getLinkData(urlId)?.uri ?? ""
    : "";
  return [
    glyph === " " ? "" : glyph,
    cell?.getWidth() ?? 1,
    link,
    cell?.getFgColorMode() ?? 0,
    cell?.getFgColor() ?? 0,
    cell?.getBgColorMode() ?? 0,
    cell?.getBgColor() ?? 0,
  ];
}

async function render(bytes, cols, rows) {
  const terminal = newTerminal(cols, rows);
  await write(terminal, bytes);
  const cells = Array.from({ length: rows }, (_, row) =>
    Array.from({ length: cols }, (_, col) => oneCell(terminal, row, col)),
  );
  const { active } = terminal.buffer;
  const cursor = [active.cursorY, active.cursorX];
  const alternate = active.type === "alternate";
  terminal.dispose();
  return { cells, cursor, alternate };
}

function compare(expected, actual, fields) {
  let count = 0;
  let first = null;
  for (let row = 0; row < expected.cells.length; row++) {
    for (let col = 0; col < expected.cells[row].length; col++) {
      const a = expected.cells[row][col].slice(0, fields);
      const b = actual.cells[row][col].slice(0, fields);
      if (JSON.stringify(a) === JSON.stringify(b)) continue;
      first ??= { row, col, xterm: a, actual: b };
      count++;
    }
  }
  return {
    count,
    first,
    cursor: { xterm: expected.cursor, actual: actual.cursor },
    alternate: { xterm: expected.alternate, actual: actual.alternate },
  };
}

function commandName(command) {
  if (command.startsWith("\x1b]")) {
    return `OSC ${command.slice(2).match(/^\d+/)?.[0] ?? "?"}`;
  }
  if (command.startsWith("\x1b[")) return `CSI ${command.slice(2)}`;
  if (command.startsWith("\x1b")) return `ESC ${command.slice(1)}`;
  return `C0 ${command.charCodeAt(0).toString(16).padStart(2, "0")}`;
}

// Trace the last command before the flagged xterm cell changed. No OSC
// payload or terminal line is copied to the command trace.
async function beforeCell(bytes, cols, rows, { row, col }) {
  const terminal = newTerminal(cols, rows);
  let previous = "start";
  let lastChange = null;
  let from = 0;
  let seen = JSON.stringify(oneCell(terminal, row, col));

  async function step(to) {
    if (to === from) return;
    await write(terminal, bytes.subarray(from, to));
    const cell = JSON.stringify(oneCell(terminal, row, col));
    if (cell !== seen) lastChange = { after: previous, byteOffset: from };
    seen = cell;
    from = to;
  }

  for (const match of bytes.toString("latin1").matchAll(controls)) {
    await step(match.index);
    previous = commandName(match[0]);
    await step(match.index + match[0].length);
  }
  await step(bytes.length);
  terminal.dispose();
  return lastChange;
}

const report = [];
let missingEvidence = false;
for (const line of read(inputs, "cases.tsv").toString().trimEnd().split("\n")) {
  const [id, file, colsText, rowsText] = line.split("\t");
  const cols = Number(colsText);
  const rows = Number(rowsText);
  const raw = read(inputs, file);
  const expected = await render(raw, cols, rows);
  const entry = {
    id, cols, rows,
    cbt: [...raw.toString("latin1").matchAll(cbt)].length,
    expectedLinkedCells: expected.cells.flat().filter((cell) => cell[2]).length,
    versions: {},
  };
  for (const [variant, folder] of [["base", base], ["fixed", fixed]]) {
    const screen = JSON.parse(read(folder, `${id}.json`));
    const snapshot = await render(read(folder, `${id}.bin`), cols, rows);
    const grid = compare(expected, screen, 2);
    const replay = compare(expected, snapshot, 7);
    const first = grid.first ?? replay.first;
    const preceding = first ? await beforeCell(raw, cols, rows, first) : null;
    entry.versions[variant] = { grid, replay, preceding };
  }
  report.push(entry);
  console.log(JSON.stringify(entry));
  if (id === "ultraviolet-294" &&
      (!entry.cbt || !entry.expectedLinkedCells ||
       !entry.versions.base.grid.count || entry.versions.fixed.grid.count ||
       entry.versions.fixed.replay.count)) missingEvidence = true;
}
fs.writeFileSync(path.join(output, "cells.json"), JSON.stringify(report, null, 2));
if (missingEvidence) process.exitCode = 1;
