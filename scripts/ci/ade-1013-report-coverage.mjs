import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const [mode, reporter] = process.argv.slice(2);
assert.ok(mode === "before" || mode === "after");
const root = mkdtempSync(join(tmpdir(), "ade-disk-coverage-"));
const utc = (ms) => new Date(ms).toISOString();
const start = (at) => ({ kind: "start", at, pid: 1234 });
const progress = (until, count, max) => ({
  kind: "progress",
  until,
  count,
  max,
});
const slow = (at, ms) => ({ kind: "slow", at, ms });
const span = (a, b) => `Disk clock recorded: ${utc(a)} to ${utc(b)} UTC`;
const before = (a) => `Disk clock: no data before ${utc(a)} UTC`;
const after = (b) => `no data after ${utc(b)} UTC`;
const base = 1798410000000;

function log(steps) {
  return [
    "     Running unittests src/lib.rs (target/debug/coverage)",
    "",
    "running 1 test",
    ...(steps
      ? [
          "test report_fixture ... FAILED",
          "",
          "failures:",
          "",
          "---- report_fixture stdout ----",
          "thread 'report_fixture' panicked at src/lib.rs:1:1:",
          ...steps,
          "",
          "failures:",
          "    report_fixture",
          "",
          "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;",
          "",
          "error: test failed, to rerun pass `-p ade-core --lib`",
          "error: 1 target failed:",
          "    `-p ade-core --lib`",
          "",
        ]
      : []),
  ].join("\n");
}

const caseStep = (time, ms) => `over at ${ms} ms; core_stopping_utc_ms=${time}`;
const windowsCase = 1798411264320;
const windowsStart = 1798411264266;
const windowsLast = 1798411265705;

const fixtures = [
  {
    name: "cutoff-after-one-five-ms-sample",
    journal: [start(base), progress(base + 5, 1, 5)],
    expected: `no slow write between ${utc(base)} and ${utc(base + 5)} UTC; ${after(base + 5)}`,
    required: [
      "test:rust: it was cut off before its end",
      "Shard-level disk timeline",
    ],
  },
  {
    name: "case-with-only-one-second-of-lead-up",
    journal: [start(base + 29_000), progress(base + 33_000, 4, 5)],
    steps: [caseStep(base + 30_000, 2_000)],
    expected: before(base + 29_000),
    absent: [after(base + 33_000), "no slow write in the requested interval"],
  },
  {
    name: "case-after-the-last-progress-snapshot",
    journal: [start(base), progress(base + 37_000, 38, 7)],
    steps: [caseStep(base + 36_000, 8_000)],
    expected: after(base + 37_000),
    absent: [before(base), "no slow write in the requested interval"],
  },
  {
    name: "healthy-journal-covers-the-case-and-its-lead-up",
    journal: [start(base), progress(base + 40_000, 41, 5)],
    steps: [caseStep(base + 35_000, 2_000)],
    expected: "Disk clock: no slow write in the requested interval",
    absent: ["no data"],
  },
  {
    name: "windows-proof-slow-red",
    journal: [
      start(windowsStart),
      slow(windowsStart, 427),
      progress(1798411264693, 1, 427),
      slow(1798411265277, 428),
      progress(windowsLast, 2, 428),
    ],
    steps: [
      `first stop ${caseStep(windowsCase - 2_000, 1)}`,
      `second stop ${caseStep(windowsCase, 1_800)}`,
    ],
    expected: after(windowsLast),
    required: [
      `Case steps: ${utc(windowsCase)} to ${utc(windowsCase + 1800)} UTC`,
      `Slow write: ${utc(windowsStart)} to ${utc(1798411264693)}, 427 ms`,
      `Slow write: ${utc(1798411265277)} to ${utc(windowsLast)}, 428 ms`,
      before(windowsStart),
    ],
  },
];

try {
  for (const {
    name,
    journal,
    steps,
    expected,
    required = [],
    absent = [],
  } of fixtures) {
    const folder = join(root, name);
    mkdirSync(folder);
    const stem = join(folder, "2-rust");
    writeFileSync(`${stem}.log`, log(steps));
    if (steps) writeFileSync(`${stem}.exit`, "101\n");
    writeFileSync(
      `${stem}.disk.jsonl`,
      journal.map((record) => JSON.stringify(record)).join("\n") + "\n",
    );

    const output = execFileSync(
      process.execPath,
      [fileURLToPath(new URL(reporter, import.meta.url)), "report", stem],
      {
        encoding: "utf8",
      },
    );
    console.log(`--- ${mode}: ${name} ---\n${output.trimEnd()}`);
    const assertion = `${name}: expected "${expected}"`;
    const check = () => {
      assert.ok(output.includes(expected), assertion);
      const head = output
        .split("\n")
        .find((line) => line.startsWith("Disk clock"));
      assert.equal(head, span(journal[0].at, journal.at(-1).until));
      for (const line of required) assert.ok(output.includes(line), line);
      for (const line of absent) assert.ok(!output.includes(line), line);
      assert.ok(!output.includes("no slow sample in the recorded interval"));
    };
    if (mode === "before") {
      assert.throws(check, { code: "ERR_ASSERTION", message: assertion });
      console.log(`RED: ${assertion}`);
    } else {
      check();
      console.log(`PASS: ${name}`);
    }
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
