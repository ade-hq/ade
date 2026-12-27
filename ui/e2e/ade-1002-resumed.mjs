import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createInterface } from "node:readline";
import xterm from "@xterm/xterm";
import { useWideSigns } from "../src/terminal/sign-width.ts";

const { Terminal } = xterm;
const [capture, result, base, tabs, fixed] = process.argv.slice(2);
const revisions = { base, tabs, fixed };
const cols = 294;
const rows = 54;
const cap = 1000;
const escape =
  /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][\s\S]*?(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]|[\x00-\x1f\x7f]/g;
const blank = ["", 1];

function commandName(command) {
  if (command.startsWith("\x1b]"))
    return `OSC ${command.slice(2).match(/^\d+/)?.[0] ?? "?"}`;
  if (command.startsWith("\x1b[")) return `CSI ${command.slice(2)}`;
  if (command.startsWith("\x1b")) return `ESC ${command.slice(1)}`;
  return `C0 ${command.charCodeAt(0).toString(16).padStart(2, "0")}`;
}

function core(exe, bytesFile, ends, cols, rows, dir, checkpoints = []) {
  fs.mkdirSync(dir, { recursive: true });
  const endsFile = path.join(dir, "ends.json");
  fs.writeFileSync(endsFile, JSON.stringify(ends));
  const run = spawnSync(
    exe,
    ["pty::screen::ade_1002_frames::export_frames", "--exact"],
    {
      env: {
        ...process.env,
        ADE_FRAME_BYTES: bytesFile,
        ADE_FRAME_ENDS: endsFile,
        ADE_FRAME_COLS: String(cols),
        ADE_FRAME_ROWS: String(rows),
        ADE_FRAME_RESULT: dir,
        ADE_FRAME_RESUMED: "1",
        ADE_FRAME_CHECKPOINTS: JSON.stringify(checkpoints),
      },
      encoding: "utf8",
    },
  );
  if (run.status !== 0 || !/1 passed; 0 failed/.test(run.stdout ?? "")) {
    throw new Error(`Renderer case failed: ${run.stdout} ${run.stderr}`);
  }
  return createInterface({
    input: fs.createReadStream(path.join(dir, "grids.jsonl")),
  });
}

async function put(terminal, bytes) {
  if (bytes.length !== 0) {
    await new Promise((done) => terminal.write(bytes, done));
  }
}

function grid(terminal, cols, rows, links) {
  const active = terminal.buffer.active;
  const cells = [];
  for (let row = 0; row < rows; row++) {
    const line = active.getLine(active.baseY + row);
    for (let col = 0; col < cols; col++) {
      const cell = line?.getCell(col);
      const width = cell?.getWidth() ?? 1;
      const raw = cell?.getChars() ?? "";
      const glyph = raw === " " ? "" : raw;
      if (links) {
        const id = cell?.extended?.urlId;
        const uri = id
          ? (terminal._core._oscLinkService.getLinkData(id)?.uri ?? "")
          : "";
        cells.push([
          glyph,
          width,
          uri,
          cell?.getFgColorMode() ?? 0,
          cell?.getFgColor() ?? 0,
          cell?.getBgColorMode() ?? 0,
          cell?.getBgColor() ?? 0,
        ]);
      } else {
        cells.push(glyph || width !== 1 ? [glyph, width] : blank);
      }
    }
  }
  return {
    cells,
    cursor: [active.cursorY, active.cursorX],
    alternate: active.type === "alternate",
  };
}

function diff(expected, actual, cols) {
  let count = 0;
  let first = null;
  for (let i = 0; i < expected.cells.length; i++) {
    const a = expected.cells[i];
    const b = actual.cells[i];
    if (a === b || a.every((value, part) => value === b[part])) continue;
    first ??= { row: Math.floor(i / cols), col: i % cols, xterm: a, core: b };
    count++;
  }
  const cursor = expected.cursor.some((value, i) => value !== actual.cursor[i])
    ? { xterm: expected.cursor, core: actual.cursor }
    : null;
  const alternate =
    expected.alternate !== actual.alternate
      ? { xterm: expected.alternate, core: actual.alternate }
      : null;
  return { count, first, cursor, alternate };
}

function expanded(frame, cols, rows) {
  const [, cursor, alternate, nonblank] = frame;
  const cells = Array(cols * rows).fill(blank);
  for (const [index, glyph, width] of nonblank) cells[index] = [glyph, width];
  return { cells, cursor, alternate };
}

function instrument(bytes, start, end) {
  const boundaries = new Map();
  const segment = bytes.subarray(start, end).toString("latin1");
  let cursor = start;
  for (const match of segment.matchAll(escape)) {
    const from = start + match.index;
    if (from > cursor) boundaries.set(from, "printable text");
    cursor = from + match[0].length;
    boundaries.set(cursor, commandName(match[0]));
  }
  if (cursor < end) boundaries.set(end, "printable text");
  return boundaries;
}

function createTerminal(cols, rows) {
  const terminal = new Terminal({ cols, rows, scrollback: 1000 });
  useWideSigns(terminal);
  return terminal;
}

async function locate(exe, bytesFile, bytes, ends, first, cols, rows, dir) {
  const prior = ends.slice(0, first.frame);
  const start = prior.at(-1) ?? 0;
  const tokens = instrument(bytes, start, first.end);
  const steps = [...prior, ...tokens.keys()];
  const frames = core(exe, bytesFile, steps, cols, rows, dir);
  const view = createTerminal(cols, rows);
  let priorOffset = 0;
  for (const end of prior) {
    await put(view, bytes.subarray(priorOffset, end));
    priorOffset = end;
  }
  let previous = start;
  let previousCommand = null;
  let cursorTrace = null;
  let index = 0;
  for await (const line of frames) {
    const end = steps[index++];
    if (index <= prior.length) continue;
    await put(view, bytes.subarray(previous, end));
    const mismatch = diff(
      grid(view, cols, rows, false),
      expanded(JSON.parse(line), cols, rows),
      cols,
    );
    const command = tokens.get(end);
    if (mismatch.cursor) {
      cursorTrace ??= { offset: previous, command, cursor: mismatch.cursor };
    }
    if (mismatch.count || mismatch.alternate) {
      view.dispose();
      return {
        offset: previous,
        end,
        command,
        bytesHex: bytes.subarray(previous, Math.min(end, previous + 24)).toString("hex"),
        previousCommand,
        cursorTrace,
        mismatch,
      };
    }
    if (command !== "printable text") previousCommand = command;
    previous = end;
  }
  view.dispose();
  return cursorTrace;
}

const bytesFile = path.join(capture, "antigravity-stream.bin");
const bytes = fs.readFileSync(bytesFile);
const reads = JSON.parse(fs.readFileSync(path.join(capture, "frames.json")));
const counts = JSON.parse(fs.readFileSync(path.join(capture, "counts.json")));
const input = counts.inputAt.resumed;
if (!Number.isInteger(input) || input < 1) throw new Error("Missing resume input boundary");
const syncEnds = [
  ...bytes.toString("latin1").matchAll(/\x1b\[\?2026l/g),
].map((match) => match.index + match[0].length);
if (syncEnds.length < 2) throw new Error("Missing synchronized output");
const ends = syncEnds;
if (ends.at(-1) !== bytes.length) ends.push(bytes.length);
const firstSecond = ends.findLast((end) => end <= (reads.findLast(({ ms }) => ms <= 1000)?.end ?? 0));
const beforeInput = ends.findLast((end) => end <= input);
const firstAfterInput = ends.find((end) => end > input);
const checkpoints = [ends[0], firstSecond, beforeInput, firstAfterInput, ends.at(-1)].filter(
  (end) => end !== undefined,
);

const outputs = Object.fromEntries(
  Object.entries(revisions).map(([name, exe]) => [
    name,
    core(exe, bytesFile, ends, cols, rows, path.join(result, name), checkpoints)[
      Symbol.asyncIterator
    ](),
  ]),
);
const report = {
  frames: ends.length,
  firstSecond,
  beforeInput,
  firstAfterInput,
  xterm: { maxHistory: 0, maxHistoryBeforeInput: 0, scrolling: 0, saturatedChanges: 0 },
  revisions: Object.fromEntries(
    Object.keys(revisions).map((name) => [name, {
      mismatchFrames: 0,
      maxHistory: 0,
      maxHistoryBeforeInput: 0,
      maxRowsLeft: 0,
      scrolling: 0,
      consecutiveLastColumnScrolls: 0,
      longestLastColumnScrollRun: 0,
      snapshots: [],
    }]),
  ),
};
const terminal = createTerminal(cols, rows);
function historyRow(view, index) {
  const line = view.buffer.normal.getLine(index);
  return line?.translateToString(true) ?? "";
}

const snapshot = createTerminal(cols, rows);
async function checkSnapshot(file, expectedLive, first = false) {
  snapshot.reset();
  await put(snapshot, fs.readFileSync(file));
  const snapshotHistory = snapshot.buffer.normal.baseY;
  const liveHistory = terminal.buffer.normal.baseY;
  let differentHistoryRows = Math.abs(snapshotHistory - liveHistory);
  let firstHistoryMismatch = null;
  for (let offset = 1; offset <= Math.min(snapshotHistory, liveHistory); offset++) {
    const reference = historyRow(terminal, liveHistory - offset);
    const restored = historyRow(snapshot, snapshotHistory - offset);
    if (reference !== restored) {
      differentHistoryRows++;
      firstHistoryMismatch ??= { offset };
    }
  }
  return {
    ...diff(expectedLive, grid(snapshot, cols, rows, true), cols),
    liveHistory,
    snapshotHistory,
    differentHistoryRows,
    firstHistoryMismatch,
    ...(first ? { firstMismatchFrame: true } : {}),
  };
}

let previous = 0;
let previousPageHistory = 0;
let previousPageHead = "";
const previousRowsLeft = {};
let read = 0;
for (const [frame, end] of ends.entries()) {
  await put(terminal, bytes.subarray(previous, end));
  while (reads[read]?.end < end) read++;
  const ms = reads[read]?.ms;
  const xtermHistory = terminal.buffer.normal.baseY;
  const xtermHead = historyRow(terminal, 0);
  const expected = grid(terminal, cols, rows, false);
  report.xterm.maxHistory = Math.max(report.xterm.maxHistory, xtermHistory);
  if (end <= input)
    report.xterm.maxHistoryBeforeInput = Math.max(report.xterm.maxHistoryBeforeInput, xtermHistory);
  if (xtermHistory > previousPageHistory) report.xterm.scrolling++;
  if (xtermHistory === cap && previousPageHistory === cap && xtermHead !== previousPageHead)
    report.xterm.saturatedChanges++;
  previousPageHistory = xtermHistory;
  previousPageHead = xtermHead;
  for (const [name, output] of Object.entries(outputs)) {
    const next = await output.next();
    if (next.done) throw new Error(`Missing frame ${frame} for ${name}`);
    const data = JSON.parse(next.value);
    const [offset, , , , [history, left, cut, checkpoint]] = data;
    if (offset !== end) throw new Error(`Wrong offset for ${name} on frame ${frame}`);
    const state = report.revisions[name];
    const actual = expanded(data, cols, rows);
    const mismatch = diff(expected, actual, cols);
    const differs = Boolean(mismatch.count || mismatch.cursor || mismatch.alternate);
    const firstMismatch = differs && !state.first;
    if (differs) {
      state.first ??= { frame, start: previous, end, ms, history, left, ...mismatch };
      state.mismatchFrames++;
    }
    state.maxHistory = Math.max(state.maxHistory, history);
    if (end <= input) state.maxHistoryBeforeInput = Math.max(state.maxHistoryBeforeInput, history);
    state.maxRowsLeft = Math.max(state.maxRowsLeft, left);
    const scrolled = left > (previousRowsLeft[name] ?? 0);
    if (scrolled) state.scrolling++;
    previousRowsLeft[name] = left;
    // The screenshot pattern needs both a displaced last-column glyph and a
    // newly scrolled history row. Count contiguous frames with both.
    const lastColumnGlyphDiffers = actual.cells.some(
      ([glyph], index) => glyph && (index + 1) % cols === 0 && glyph !== expected.cells[index][0],
    );
    if (scrolled && lastColumnGlyphDiffers) {
      state.consecutiveLastColumnScrolls++;
      state.longestLastColumnScrollRun = Math.max(
        state.longestLastColumnScrollRun,
        state.consecutiveLastColumnScrolls,
      );
      state.firstLastColumnScroll ??= { frame, start: previous, end, ms };
    } else {
      state.consecutiveLastColumnScrolls = 0;
    }
    if (checkpoint || firstMismatch) {
      let folder = path.join(result, name);
      if (!checkpoint) {
        folder = path.join(result, `${name}-first-snapshot`);
        const rerun = core(revisions[name], bytesFile, ends.slice(0, frame + 1), cols, rows, folder, [end]);
        rerun.close();
      }
      state.snapshots.push({
        frame,
        cut,
        end,
        ms,
        history,
        left,
        ...await checkSnapshot(path.join(folder, `snapshot-${end}.bin`), grid(terminal, cols, rows, true), firstMismatch),
      });
    }
  }
  previous = end;
}
for (const [name, output] of Object.entries(outputs)) {
  if (!(await output.next()).done) throw new Error(`Unexpected extra frame for ${name}`);
  const state = report.revisions[name];
  if (state.first)
    state.trace = await locate(
      revisions[name],
      bytesFile,
      bytes,
      ends,
      state.first,
      cols,
      rows,
      path.join(result, `${name}-trace`),
    );
}
snapshot.dispose();
terminal.dispose();
fs.writeFileSync(path.join(result, "resumed-summary.json"), JSON.stringify(report, null, 2));
console.log(JSON.stringify(report));
if (report.xterm.maxHistoryBeforeInput <= 110)
  throw new Error("The resumed client did not redraw more than 110 history rows before input");
if (report.xterm.maxHistory !== cap)
  throw new Error("The streamed answer did not fill the default xterm history");
