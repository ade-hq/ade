import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createInterface } from "node:readline";
import xterm from "@xterm/xterm";
import { useWideSigns } from "../src/terminal/sign-width.ts";

const { Terminal } = xterm;
const [originalCapture, edgeCapture, result, base, fixed] =
  process.argv.slice(2);
const probes = JSON.parse(
  fs.readFileSync(
    new URL(
      "../../crates/ade-core/tests/fixtures/terminal/cursor-edges.json",
      import.meta.url,
    ),
    "utf8",
  ),
);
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

function core(exe, bytesFile, ends, cols, rows, dir) {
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
  await put(view, bytes.subarray(0, start));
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
        command,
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

async function compareCase(id, bytes, ends, cols, rows) {
  const dir = path.join(result, id);
  fs.mkdirSync(dir, { recursive: true });
  const bytesFile = path.join(dir, "stream.bin");
  fs.writeFileSync(bytesFile, bytes);
  const revisions = { base, fixed };
  const frames = Object.fromEntries(
    Object.entries(revisions).map(([name, exe]) => [
      name,
      core(exe, bytesFile, ends, cols, rows, path.join(dir, name))[
        Symbol.asyncIterator
      ](),
    ]),
  );
  const report = {
    id,
    cols,
    rows,
    frames: ends.length,
    base: {},
    fixed: {},
    cbtFrames: [],
  };
  const view = createTerminal(cols, rows);
  let previous = 0;
  let history = 0;
  const edge = {
    rightmostCell: 0,
    bottomRightCell: 0,
    scrolling: 0,
    first: null,
  };
  for (const [frame, end] of ends.entries()) {
    await put(view, bytes.subarray(previous, end));
    const expected = grid(view, cols, rows, false);
    if (cols === 294) {
      const above = expected.cells.some(
        ([glyph], index) =>
          glyph && index < (rows - 1) * cols && (index + 1) % cols === 0,
      );
      const atBottom = Boolean(expected.cells.at(-1)[0]);
      const nextHistory = view.buffer.active.baseY;
      if (above) edge.rightmostCell++;
      if (atBottom) edge.bottomRightCell++;
      if (nextHistory > history) {
        edge.scrolling++;
        if (above && atBottom) edge.first ??= frame;
      }
      history = nextHistory;
    }
    const tabs = [
      ...bytes
        .subarray(previous, end)
        .toString("latin1")
        .matchAll(/\x1b\[[0-9]*Z/g),
    ];
    const tabFrame = tabs.length
      ? {
          frame,
          commands: tabs.map((match) => [
            previous + match.index,
            commandName(match[0]),
          ]),
        }
      : null;
    for (const variant of ["base", "fixed"]) {
      const line = await frames[variant].next();
      if (line.done)
        throw new Error(`Missing renderer frame ${frame} in ${variant}`);
      const cells = JSON.parse(line.value);
      if (cells[0] !== end)
        throw new Error(`Wrong renderer offset in ${variant}`);
      const current = expanded(cells, cols, rows);
      const mismatch = diff(expected, current, cols);
      if (mismatch.cursor)
        report[variant].firstCursor ??= { frame, end, ...mismatch.cursor };
      if (mismatch.count || mismatch.alternate) {
        report[variant].first ??= { frame, end, ...mismatch };
      }
      if (ends.length === 1) {
        report[variant].firstRow = current.cells.slice(0, cols);
        report[variant].xtermFirstRow = expected.cells.slice(0, cols);
      }
      report[variant].last = mismatch;
      if (tabFrame) tabFrame[variant] = mismatch;
    }
    if (tabFrame) report.cbtFrames.push(tabFrame);
    previous = end;
  }
  if (cols === 294) report.edge = edge;
  for (const framesForVariant of Object.values(frames)) {
    if (!(await framesForVariant.next()).done)
      throw new Error("Unexpected renderer frame");
  }
  if (ends.length > 1) {
    const expected = grid(view, cols, rows, true);
    for (const [name, exe] of Object.entries(revisions)) {
      const variant = report[name];
      if (variant.first || variant.firstCursor) {
        variant.trace = await locate(
          exe,
          bytesFile,
          bytes,
          ends,
          variant.first ?? variant.firstCursor,
          cols,
          rows,
          path.join(dir, `${name}-trace`),
        );
      }
      const snapshot = createTerminal(cols, rows);
      await put(
        snapshot,
        fs.readFileSync(path.join(dir, name, "snapshot.bin")),
      );
      variant.finalReplay = diff(
        expected,
        grid(snapshot, cols, rows, true),
        cols,
      );
      snapshot.dispose();
    }
  }
  view.dispose();
  console.log(JSON.stringify(report));
  return report;
}

const answers = [];
for (const [id, steps] of Object.entries(probes)) {
  const chunks = steps.map(({ output }) => Buffer.from(output));
  let end = 0;
  const ends = chunks.map((chunk) => (end += chunk.length));
  answers.push(await compareCase(id, Buffer.concat(chunks), ends, 8, 4));
}
for (const [id, capture] of [
  ["antigravity-original", originalCapture],
  ["antigravity-right-edge", edgeCapture],
]) {
  const raw = fs.readFileSync(path.join(capture, "antigravity-stream.bin"));
  const received = JSON.parse(
    fs.readFileSync(path.join(capture, "frames.json"), "utf8"),
  );
  const synchronized = [
    ...raw.toString("latin1").matchAll(/\x1b\[\?2026l/g),
  ].map((match) => match.index + match[0].length);
  const ends =
    synchronized.length > 1 ? synchronized : received.map((frame) => frame.end);
  if (ends.at(-1) !== raw.length) ends.push(raw.length);
  if (ends.length < 2) throw new Error("No captured terminal updates");
  answers.push(await compareCase(id, raw, ends, 294, 54));
}
fs.writeFileSync(
  path.join(result, "comparison.json"),
  JSON.stringify(answers, null, 2),
);
for (const { id, base, fixed } of answers.slice(
  0,
  Object.keys(probes).length,
)) {
  if ((!base.first && !base.firstCursor) || fixed.first || fixed.firstCursor) {
    throw new Error(`Expected baseline mismatch and fixed parity in ${id}`);
  }
}
for (const { id, fixed } of answers.slice(Object.keys(probes).length)) {
  if (
    fixed.first ||
    fixed.firstCursor ||
    fixed.finalReplay.count ||
    fixed.finalReplay.cursor ||
    fixed.finalReplay.alternate
  ) {
    throw new Error(`Fixed core and xterm differ in ${id}`);
  }
}
