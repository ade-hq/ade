// ADE-675, probe, never merged: what real shells leave on the screen of xterm
// after 120 columns, 45 and 120 again, with `reflowCursorLine` and without.
import { spawn } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { setTimeout as sleep } from "node:timers/promises";

const require = createRequire(import.meta.url);
const { Terminal } = require("@xterm/xterm");
const [system, container, out] = process.argv.slice(2);
mkdirSync(out, { recursive: true });

const SHELLS = {
  bash: ["/bin/bash"],
  zsh: ["/bin/zsh"],
  "zsh-right": ["/bin/zsh"],
  fish: ["/usr/bin/fish"],
};
const words = (count) =>
  Array.from(
    { length: count },
    (_, index) => `w${String(index + 1).padStart(3, "0")}`,
  ).join(" ");
const COMMAND = `echo ${words(50)}`;
const WIDE = [120, 30];
const NARROW = [45, 30];
const steps = [];
for (let cols = 115; cols > 45; cols -= 5) steps.push([cols, 30]);
/** `full`: the screen is full and has a history. */
const CASES = {
  typed: { typed: true },
  "typed-full": { full: true, typed: true },
  "typed-start-full": { full: true, typed: true, keys: "\x01" },
  "typed-phone-height": {
    full: true,
    typed: true,
    wide: [120, 40],
    narrow: [45, 24],
  },
  "typed-drag": { full: true, typed: true, steps },
  output: { output: true },
  "output-full": { full: true, output: true },
  "output-phone-height": {
    full: true,
    output: true,
    wide: [120, 40],
    narrow: [45, 24],
  },
  "output-drag": { full: true, output: true, steps },
  "output-typed-full": { full: true, output: true, typed: true },
  // No shell reads keys while its program runs, so one shell is enough.
  "running-full": { full: true, output: true, running: true, only: "bash" },
};

function read(terminal) {
  const buffer = terminal.buffer.active;
  const rows = [];
  const lines = [];
  for (let row = 0; row < buffer.length; row++) {
    const line = buffer.getLine(row);
    const text = line.translateToString(false);
    rows.push((line.isWrapped ? "+" : " ") + text.trimEnd());
    if (line.isWrapped && lines.length > 0) lines[lines.length - 1] += text;
    else lines.push(text);
  }
  const at = buffer.baseY + buffer.cursorY;
  let before = buffer
    .getLine(at)
    .translateToString(false)
    .slice(0, buffer.cursorX);
  for (let row = at; row > 0 && buffer.getLine(row).isWrapped; row--)
    before = buffer.getLine(row - 1).translateToString(false) + before;
  let after = buffer.getLine(at).translateToString(false).slice(buffer.cursorX);
  for (let row = at + 1; row < buffer.length; row++)
    after += ` ${buffer.getLine(row).translateToString(true)}`;
  return {
    size: [terminal.cols, terminal.rows],
    base: buffer.baseY,
    cursor: [buffer.cursorY, buffer.cursorX],
    before: before.slice(-10),
    after: after.trim().replace(/\s+/g, " ").slice(0, 60),
    rows,
    lines: lines.map((line) => line.trimEnd()),
  };
}

/** How often each word stands in the whole buffer, a wrapped line as one. */
function count(state, spec) {
  const text = state.lines.join("\n");
  const seen = (pattern, total) => {
    const found = new Map();
    for (const [, number] of text.matchAll(pattern))
      found.set(Number(number), (found.get(Number(number)) ?? 0) + 1);
    let lost = 0;
    let twice = 0;
    for (let number = 1; number <= total; number++) {
      const times = found.get(number) ?? 0;
      if (times === 0) lost++;
      twice += Math.max(0, times - 1);
    }
    return { lost, twice };
  };
  return {
    typed: spec.typed ? seen(/\bw(\d{3})(?!\d)/g, 50) : undefined,
    output: spec.output ? seen(/o(\d{4})(?!\d)/g, 200) : undefined,
    above: spec.full ? seen(/^line (\d+)$/gm, 40) : undefined,
    prompts: [...text.matchAll(/box/g)].length,
  };
}

async function play(shell, name, spec, reflowCursorLine) {
  const wide = spec.wide ?? WIDE;
  const narrow = spec.narrow ?? NARROW;
  const terminal = new Terminal({
    cols: wide[0],
    rows: wide[1],
    scrollback: 5_000,
    allowProposedApi: true,
    reflowCursorLine,
  });
  const events = [];
  const child = spawn(
    "docker",
    [
      "exec",
      "-i",
      "-u",
      "dev",
      container,
      "python3",
      "/probe/bridge.py",
      String(wide[0]),
      String(wide[1]),
      shell === "zsh-right" ? "right" : "plain",
      ...SHELLS[shell],
    ],
    { stdio: ["pipe", "pipe", "inherit"] },
  );
  let last = Date.now();
  let queue = Promise.resolve();
  const send = (message) => child.stdin.write(`${JSON.stringify(message)}\n`);
  const type = (text) => send({ in: Buffer.from(text).toString("base64") });
  // Only what the core answers (Callbacks::unhandled_csi in pty/screen.rs).
  terminal.onData((data) => {
    if (/^\x1b\[(?:\d+;\d+R|0n)$/.test(data)) type(data);
    else if (/^\x1b\[\?[\d;]*c$/.test(data)) type("\x1b[?1;2c");
    else if (/^\x1b\[>[\d;]*c$/.test(data)) type("\x1b[>0;0;0c");
  });
  let pending = "";
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (text) => {
    last = Date.now();
    pending += text;
    const lines = pending.split("\n");
    pending = lines.pop();
    for (const line of lines) {
      const event = JSON.parse(line);
      events.push(event);
      const bytes = Buffer.from(event.out, "base64");
      queue = queue.then(
        () => new Promise((resolve) => terminal.write(bytes, resolve)),
      );
    }
  });
  const quiet = async (least, idle) => {
    const start = Date.now();
    while (Date.now() - start < least || Date.now() - last < idle)
      await sleep(20);
    await queue;
  };
  const resize = async (size, least, idle) => {
    // The product's order: the page's terminal first, then the PTY's answer.
    await queue;
    events.push({ size });
    terminal.resize(...size);
    send({ size });
    await quiet(least, idle);
  };
  const states = {};
  const mark = (state) => {
    events.push({ mark: state });
    const seen = read(terminal);
    states[state] = { ...seen, counts: count(seen, spec) };
  };
  try {
    for (let tries = 0; ; tries++) {
      await quiet(600, 400);
      if (read(terminal).lines.some((line) => line.includes("box"))) break;
      if (tries === 20) throw new Error(`${shell} shows no prompt`);
    }
    if (spec.full) {
      type("seq -f 'line %g' 40\r");
      await quiet(500, 300);
    }
    if (spec.output) {
      type(spec.running ? "cat long.txt; sleep 90\r" : "cat long.txt\r");
      await quiet(500, 300);
    }
    if (spec.typed) {
      for (let at = 0; at < COMMAND.length; at += 10) {
        type(COMMAND.slice(at, at + 10));
        await sleep(15);
      }
      await quiet(400, 300);
    }
    if (spec.keys) {
      type(spec.keys);
      await quiet(400, 300);
    }
    mark("before");
    for (const size of spec.steps ?? []) await resize(size, 60, 40);
    await resize(narrow, 700, 400);
    mark("narrow");
    for (const size of [...(spec.steps ?? [])].reverse())
      await resize(size, 60, 40);
    await resize(wide, 700, 400);
    mark("back");
    if (!spec.running) {
      type("Z");
      await quiet(400, 300);
      mark("key");
    }
  } finally {
    child.stdin.end();
    child.kill();
    terminal.dispose();
  }
  return { system, shell, name, reflowCursorLine, states, events };
}

const jobs = [];
for (const shell of Object.keys(SHELLS))
  for (const [name, spec] of Object.entries(CASES))
    for (const setting of [false, true])
      for (const round of [1, 2])
        if (!spec.only || spec.only === shell)
          jobs.push({ shell, name, spec, setting, round });
const results = [];
const failed = [];
await Promise.all(
  Array.from({ length: 10 }, async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) {
      const { shell, name, spec, setting, round } = job;
      try {
        results.push({ ...(await play(shell, name, spec, setting)), round });
      } catch (error) {
        failed.push(`${shell} ${name} ${setting} ${round}: ${error.stack}`);
      }
    }
  }),
);

const order = (result) =>
  Object.keys(SHELLS).indexOf(result.shell) * 1_000 +
  Object.keys(CASES).indexOf(result.name) * 10 +
  Number(result.reflowCursorLine) * 2 +
  result.round;
results.sort((a, b) => order(a) - order(b));
const pair = (value) => (value ? `${value.lost}/${value.twice}` : "-");
const table = [
  "| Shell | Case | Setting | State | Typed lost/extra | Output lost/extra | Lines above lost/extra | Prompts | Cursor row,col | Text before the cursor | Text after it | Both rounds alike |",
  "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
];
let text = "";
for (const result of results) {
  if (result.round !== 1) continue;
  const other = results.find(
    (each) =>
      each.round === 2 &&
      each.shell === result.shell &&
      each.name === result.name &&
      each.reflowCursorLine === result.reflowCursorLine,
  );
  const setting = result.reflowCursorLine ? "on" : "off";
  for (const [name, state] of Object.entries(result.states)) {
    const { counts } = state;
    const alike =
      other &&
      JSON.stringify(other.states[name].rows) === JSON.stringify(state.rows) &&
      String(other.states[name].cursor) === String(state.cursor);
    table.push(
      `| ${result.shell} | ${result.name} | ${setting} | ${name} | ${pair(counts.typed)} | ${pair(counts.output)} | ${pair(counts.above)} | ${counts.prompts} | ${state.cursor.join(",")} | \`${state.before}\` | \`${state.after}\` | ${alike ? "yes" : "NO"} |`,
    );
    text += `\n=== ${system} ${result.shell} | ${result.name} | reflowCursorLine ${setting} | ${name} ${state.size.join("x")} | cursor row ${state.cursor[0]} col ${state.cursor[1]} | history ${state.base}\n`;
    text += state.rows
      .map((row, index) => {
        const at = index - state.base;
        const sign = at === state.cursor[0] ? ">" : at < 0 ? "h" : " ";
        return `${sign}${row}`;
      })
      .join("\n")
      .trimEnd();
    text += "\n";
  }
}
writeFileSync(`${out}/table.md`, `${table.join("\n")}\n`);
writeFileSync(`${out}/rows.txt`, text);
writeFileSync(`${out}/results.json`, JSON.stringify(results));
writeFileSync(`${out}/failed.txt`, failed.join("\n"));
console.log(table.join("\n"));
console.log(`${results.length} runs, ${failed.length} failed`);
console.log(failed.join("\n"));

// The same bytes in a page, as the phone shows them.
const { chromium } = require("@playwright/test");
const lib = require.resolve("@xterm/xterm");
const font = readFileSync(
  "ui/public/fonts/jetbrains-mono-regular.woff2",
).toString("base64");
const browser = await chromium.launch({ channel: "chrome" });
const differ = [];
async function picture(result, state) {
  const { size, rows } = result.states[state];
  const width = state === "narrow" ? 390 : 1_024;
  const page = await browser.newPage({
    viewport: { width, height: 700 },
    deviceScaleFactor: 2,
  });
  await page.setContent(
    `<style>@font-face{font-family:Probe;src:url(data:font/woff2;base64,${font})}body{margin:0;background:#000}</style><div id="host"></div>`,
  );
  await page.addStyleTag({
    path: lib.replace("lib/xterm.js", "css/xterm.css"),
  });
  await page.addScriptTag({ path: lib });
  const shown = await page.evaluate(
    async ({ events, state, reflowCursorLine, start }) => {
      await document.fonts.load("14px Probe");
      const terminal = new globalThis.Terminal({
        cols: start[0],
        rows: start[1],
        scrollback: 5_000,
        allowProposedApi: true,
        reflowCursorLine,
        fontFamily: "Probe",
        fontSize: 14,
        scrollbar: { width: 10 },
      });
      terminal.open(document.getElementById("host"));
      for (const event of events) {
        if (event.mark === state) break;
        if (event.size) terminal.resize(...event.size);
        if (event.out) {
          const bytes = Uint8Array.from(atob(event.out), (sign) =>
            sign.charCodeAt(0),
          );
          await new Promise((resolve) => terminal.write(bytes, resolve));
        }
      }
      terminal.focus();
      await new Promise((resolve) => setTimeout(resolve, 150));
      const buffer = terminal.buffer.active;
      return Array.from({ length: buffer.length }, (_, row) => {
        const line = buffer.getLine(row);
        return (
          (line.isWrapped ? "+" : " ") + line.translateToString(false).trimEnd()
        );
      });
    },
    {
      events: result.events,
      state,
      reflowCursorLine: result.reflowCursorLine,
      start: result.states.before.size,
    },
  );
  const name = `${system}-${result.shell}-${result.name}-${result.reflowCursorLine ? "on" : "off"}-${state}`;
  if (JSON.stringify(shown) !== JSON.stringify(rows)) differ.push(name);
  const box = await page.locator(".xterm-screen").boundingBox();
  await page.screenshot({
    path: `${out}/${name}-${size[0]}.png`,
    clip: { x: 0, y: 0, width, height: Math.ceil(box.height) },
  });
  await page.close();
}
for (const result of results)
  if (
    result.round === 1 &&
    ["typed-full", "output-full", "running-full"].includes(result.name)
  )
    for (const state of ["narrow", "back"]) await picture(result, state);
await browser.close();
console.log(
  `pictures that differ from the rows: ${differ.join(", ") || "none"}`,
);
if (failed.length > 0 || differ.length > 0) process.exitCode = 1;
