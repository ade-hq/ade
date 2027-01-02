import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { windowsCases } from "../windows-cases.mjs";

const root = new URL("../../../", import.meta.url);
const script = fileURLToPath(new URL("../windows-cases.mjs", import.meta.url));
const { scripts } = JSON.parse(
  readFileSync(new URL("package.json", root), "utf8"),
);
const scratch = mkdtempSync(join(tmpdir(), "ade-windows-cases-"));
test.after(() => rmSync(scratch, { recursive: true }));

const ui = [
  `$ ${scripts["test:ui"]}`,
  " ✓ src/shell/menu.test.ts (5 tests) 8ms",
  " Test Files  1 passed (1)",
  "      Tests  1 failed | 3 passed | 1 skipped (5)",
  "$ vite build --config ui/vite.config.ts",
];
const rust = `$ ${scripts["test:rust"]}`;
const loopback = `$ ${scripts["test:rust:loopback"]}`;
const desktop = `$ ${scripts["test:rust:desktop-e2e"]}`;
const running = (name) =>
  `     Running unittests src\\lib.rs (target\\debug\\build\\${name}\\out\\x-0a1b.exe)`;
const whole = [
  running("core"),
  "running 3 tests",
  "test paths::works ... ok",
  "test paths::later ... ignored, a measurement, not a check",
  "test paths::other ... ok",
  "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s",
];
const cut = [
  running("core"),
  "running 6 tests",
  // What a program prints for itself can follow the result without a line break.
  "test paths::works ... okProject 1 start-up recovery: git_failed",
  "test paths::slow has been running for over 60 seconds",
  "test paths::slash ... FAILED",
  "test paths::later ... ignored, a measurement, not a check",
];
const stopped = "error: test failed, to rerun pass `-p core --lib`";
const read = (...lines) => windowsCases(lines.flat().join("\n"));
const title = (text) => text.split("\n")[0];
const row = (text, part) =>
  text.split("\n").find((line) => line.startsWith(`| ${part} |`));

test("a run to its end counts every part and has nothing without a result", () => {
  const text = read(ui, rust, whole, whole, loopback, whole, desktop, whole);
  assert.equal(
    title(text),
    "# Windows unit tests: 12 cases ran, 1 failed, 0 without a result",
  );
  assert.equal(row(text, "test:ui"), "| test:ui | 4 | 1 | 0 | 1 |");
  assert.equal(row(text, "test:rust"), "| test:rust | 4 | 0 | 0 | 2 |");
  assert.doesNotMatch(text, /never started/);
});

test("lifting a platform guard reduces the skip count and increases the ran count", () => {
  const recorded = [
    ...whole.slice(0, 4),
    "test paths::other ... ",
    "left out, 1 so far: paths::other: needs a native launcher fixture",
    "ok",
    whole.at(-1),
  ];
  const guarded = read(ui, rust, recorded, loopback, whole, desktop, whole);
  const lifted = read(ui, rust, whole, loopback, whole, desktop, whole);
  assert.match(guarded, /9 cases ran/);
  assert.match(guarded, /Rust cases that did nothing here: 1/);
  assert.match(guarded, /paths::other: needs a native launcher fixture/);
  assert.match(lifted, /10 cases ran/);
  assert.match(lifted, /Rust cases that did nothing here: 0/);
});

test("a failed result prevails over a skip record", () => {
  const log = [
    running("core"),
    "running 1 test",
    "left out, 1 so far: paths::slash: needs a native launcher fixture",
    "test paths::slash ... FAILED",
    "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s",
  ];
  const text = read(ui, rust, log, loopback, whole, desktop, whole);
  assert.equal(row(text, "test:rust"), "| test:rust | 1 | 1 | 0 | 0 |");
  assert.match(text, /Rust cases that did nothing here: 0/);
});

test("a should-panic failure has a name even when the program is cut off", () => {
  const text = read(ui, rust, [
    running("core"),
    "running 2 tests",
    "left out, 1 so far: paths::slash: the case returned before panicking",
    "test paths::slash - should panic ... FAILED",
  ]);
  assert.equal(row(text, "test:rust"), "| test:rust | 1 | 1 | 1 | 0 |");
  assert.match(text, /Rust cases that did nothing here: 0/);
});

test("an interrupted result can leave the skip count unknown", () => {
  const text = read(ui, rust, [
    running("core"),
    "running 1 test",
    "left out, 1 so far: paths::works: needs a native fixture",
    "test paths::works ... unrelated stderr",
    "ok",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s",
  ]);
  assert.match(text, /Rust cases that did nothing here: unknown/);
  assert.equal(row(text, "test:rust"), "| test:rust | unknown | 0 | 0 | 0 |");
});

test("a cut program counts the cases it announced and never finished", () => {
  for (const end of [[], [stopped]]) {
    const text = read(ui, rust, whole, cut, end);
    assert.equal(
      title(text),
      "# Windows unit tests: 8 cases ran, 2 failed, 3 without a result, and programs that never started",
    );
    assert.equal(row(text, "test:rust"), "| test:rust | 4 | 1 | 3 | 2 |");
  }
});

test("a program that a case started again adds no case and is not the end", () => {
  const text = read(ui, rust, cut, [
    "running 1 test",
    "test paths::slash ... FAILED",
    "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.01s",
  ]);
  assert.equal(row(text, "test:rust"), "| test:rust | 2 | 1 | 3 | 1 |");
});

test("what did not start is named and in no number", () => {
  const text = read(ui, rust, cut, stopped);
  assert.match(
    text,
    /\n- test:rust: stopped at `-p core --lib`, the programs after it did not start\n/,
  );
  assert.match(text, /\n- test:rust:loopback: did not start\n/);
  assert.equal(
    row(text, "test:rust:desktop-e2e"),
    "| test:rust:desktop-e2e | - | - | - | - |",
  );
  assert.match(
    read(ui, rust, "   Compiling core v0.1.0"),
    /\n- test:rust: no test program started\n/,
  );
  assert.match(read(ui.slice(0, 2)), /\n- test:ui: no count printed\n/);
});

test("a headline without a lost case still says when something never started", () => {
  const red = [
    running("core"),
    "running 1 test",
    "test paths::slash ... FAILED",
  ];
  const end =
    "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s";
  for (const [lines, counts] of [
    [[ui, rust, red, end, stopped], "5 cases ran, 2 failed"],
    [[ui, rust, whole, loopback, whole], "8 cases ran, 1 failed"],
    [[""], "0 cases ran, 0 failed"],
  ])
    assert.equal(
      title(read(...lines)),
      `# Windows unit tests: ${counts}, 0 without a result, and programs that never started`,
    );
});

test("the command reads a Windows log, writes the summary and never judges", () => {
  const log = join(scratch, "run.log");
  const summary = join(scratch, "summary.md");
  writeFileSync(
    log,
    [...ui, rust, ...cut]
      .join("\r\n")
      .replace("Tests  1 failed", "Tests \u001b[22m \u001b[31m1 failed"),
  );
  const { status, stdout } = spawnSync(process.execPath, [script, log], {
    encoding: "utf8",
    env: { ...process.env, GITHUB_STEP_SUMMARY: summary },
  });
  assert.equal(status, 0);
  assert.equal(
    title(stdout),
    "# Windows unit tests: 6 cases ran, 2 failed, 3 without a result, and programs that never started",
  );
  assert.equal(readFileSync(summary, "utf8"), stdout);
});
