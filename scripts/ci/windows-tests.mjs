#!/usr/bin/env node
// Compares a whole run of the Windows unit tests with the failures we know of.
//   node scripts/ci/windows-tests.mjs [--split] <folder of the run> [<list>]
// gate.yml collects each part's log and exit code, plus the Vitest JSON report. A new failure
// makes the run red. A gone name is informational. A part that failed to compile, was cut off
// or never ran makes the run red with that reason and leaves gone names unjudged. The script
// writes every failed test to failures.txt in the same format as the known list.
import {
  appendFileSync,
  existsSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  countsOf,
  failureNamesOf,
  linesOf,
  outcomesOf,
  programsOf,
} from "./windows-report.mjs";

export { countsOf, linesOf, programsOf } from "./windows-report.mjs";

export const LIST = fileURLToPath(
  new URL("windows/known-failures.txt", import.meta.url),
);
// Every part of `test` in package.json but the web build; the fixture holds them to that.
export const parts = [
  { id: "1-ui", script: "test:ui", read: readVitest },
  { id: "2-rust", script: "test:rust", read: readCargo },
  { id: "3-loopback", script: "test:rust:loopback", read: readCargo },
  { id: "4-desktop", script: "test:rust:desktop-e2e", read: readCargo },
];
// The nightly run splits loopback. The full gate also splits the workspace.
export const loopbackParts = [
  ...parts,
  {
    id: "5-loopback-standing",
    script: "test:rust:loopback (standing)",
    read: readCargo,
  },
];
export const splitParts = [
  ...loopbackParts,
  { id: "6-core-library", script: "test:rust (core library)", read: readCargo },
  {
    id: "7-rust-libraries",
    script: "test:rust (other libraries)",
    read: readCargo,
  },
  { id: "8-rust-docs", script: "test:rust (doctests)", read: readCargo },
  {
    id: "9-core-accounts",
    script: "test:rust (standing and paid sign-in)",
    read: readCargo,
  },
  {
    id: "10-loopback-other",
    script: "test:rust:loopback (binaries and integration tests)",
    read: readCargo,
  },
  {
    id: "11-loopback-docs",
    script: "test:rust:loopback (doctests)",
    read: readCargo,
  },
];
export const NEW_FAILURES = 3;
const FLAKY = "[comes and goes]";

function describesProgram(name, header) {
  const [pkg, kind, target] = name.split(" ");
  const source = header.replaceAll("\\", "/");
  if (kind === "--test") return source.includes(`tests/${target}.rs (`);
  return (
    kind === "--lib" &&
    source.includes("unittests ") &&
    source.includes(`/${pkg.replaceAll("-", "_")}-`)
  );
}

// One failure per line, `<target>: <test>`, the target as `cargo test -p` takes it.
export function readList(text) {
  const known = new Set();
  const flaky = new Set();
  let names = known;
  for (const line of text.split(/\r?\n/)) {
    if (!line || line.startsWith("#")) continue;
    if (line === FLAKY) {
      names = flaky;
      continue;
    }
    if (!/^\S.*: \S/.test(line) || known.has(line) || flaky.has(line))
      throw new Error(`The list has a wrong or repeated line: ${line}`);
    names.add(line);
  }
  return { known, flaky };
}

export function readProgram(lines) {
  const rerun = lines
    .map((line) =>
      line.match(/^error: (?:doc)?test failed, to rerun pass `(?:-p )?(.+)`$/),
    )
    .find(Boolean)?.[1];
  const { announced, end, counts, complete } = countsOf(lines);
  // A program with `harness = false` counts nothing and passes or fails as one.
  if (announced === undefined && !counts)
    return {
      rerun,
      passed: 0,
      failures: rerun ? [`${rerun}: the whole program`] : [],
    };
  const where = rerun ?? lines[0].trim().replace(/ \(.*\)$/, "");
  const { ran, left, results, failed, ignored, skipProblem } =
    outcomesOf(lines);
  const observed = {
    rerun,
    ran,
    ignored,
    skipUnknown: Boolean(skipProblem),
    left: [...left].map(([name, reason]) => ({
      name,
      reason,
      header: lines[0],
      rerun,
    })),
    skipped: [...results]
      .filter(([, result]) => result === "ignored")
      .map(([name]) => ({ name, header: lines[0], rerun })),
  };
  if (!complete)
    return { ...observed, problem: `${where} ended without its result` };
  const measured = counts[3];
  const failures = failureNamesOf(lines, end);
  if (failed && (!rerun || failures.length !== failed))
    return { ...observed, problem: `${where} does not name its failed tests` };
  // Every test passed and Cargo still names the program: it crashed on its way out.
  const red = failed ? failures : rerun ? ["the whole program"] : [];
  return {
    ...observed,
    passed: ran - failed - measured,
    failures: red.map((name) => `${rerun}: ${name}`),
    problem: skipProblem && `${where}: ${skipProblem}`,
  };
}

function readCargo({ log, exit }) {
  const lines = linesOf(log);
  const programs = programsOf(lines).map(readProgram);
  const problems = programs.flatMap(({ problem }) => problem ?? []);
  const broken = lines.find((line) =>
    line.startsWith("error: could not compile "),
  );
  if (broken) problems.unshift(broken.slice("error: ".length));
  else if (!programs.length) problems.push("no test program started");
  else if (exit !== undefined) {
    // Cargo counts the red programs in its last lines, so a run stopped between two programs
    // shows here even when the shell still wrote an exit code.
    const red = programs.filter(({ rerun }) => rerun).length;
    const counted = lines
      .map((line) => line.match(/^error: (\d+) targets? failed:$/))
      .find(Boolean)?.[1];
    if (exit === 0 ? red : Number(counted) !== red)
      problems.push(`Cargo did not reach its end (exit code ${exit})`);
  }
  return {
    passed: programs.reduce((sum, { passed = 0 }) => sum + passed, 0),
    ran: programs.reduce((sum, { ran = 0 }) => sum + ran, 0),
    ignored: programs.reduce((sum, { ignored = 0 }) => sum + ignored, 0),
    skipUnknown: programs.some(({ skipUnknown }) => skipUnknown),
    left: programs.flatMap(({ left = [] }) => left),
    skipped: programs.flatMap(({ skipped = [] }) => skipped),
    failures: programs.flatMap(({ failures = [] }) => failures),
    problems,
  };
}

function readVitest({ report, exit }) {
  if (report === undefined)
    return { passed: 0, failures: [], problems: ["Vitest wrote no report"] };
  let parsed;
  try {
    parsed = JSON.parse(report);
  } catch {
    return {
      passed: 0,
      failures: [],
      problems: ["Vitest's report cannot be read"],
    };
  }
  const { numPassedTests, numFailedTests, testResults } = parsed;
  const vitestSkipped = testResults.reduce(
    (sum, { assertionResults }) =>
      sum +
      assertionResults.filter(
        ({ status }) => status === "skipped" || status === "todo",
      ).length,
    0,
  );
  const failures = testResults.flatMap(({ name, status, assertionResults }) => {
    const file = name.replaceAll("\\", "/").replace(/^.*\/ui\/(?=src\/)/, "");
    const failed = assertionResults
      .filter((test) => test.status === "failed")
      .map(({ ancestorTitles, title }) =>
        [...ancestorTitles, title].filter(Boolean).join(" > "),
      );
    // A file that does not load, or whose worker ended, has no failed test of its own.
    if (status === "failed" && !failed.length) failed.push("the whole file");
    return failed.map((test) => `vitest ${file}: ${test}`);
  });
  const problems = [];
  if (!testResults.length) problems.push("Vitest ran no test file");
  if (exit !== undefined && (exit === 0) !== (failures.length === 0))
    problems.push(
      `Vitest ended with exit code ${exit} and names ${failures.length} failed tests`,
    );
  return {
    passed: numPassedTests,
    ran: numPassedTests + numFailedTests,
    vitestSkipped,
    failures,
    problems,
  };
}

export function readPart(folder, { id, script, read }) {
  const file = (suffix) => {
    const path = join(folder, `${id}.${suffix}`);
    return existsSync(path) ? readFileSync(path, "utf8") : undefined;
  };
  const log = file("log");
  if (log === undefined)
    return { script, passed: 0, failures: [], problems: ["it did not run"] };
  const written = file("exit")?.trim();
  const exit = /^\d+$/.test(written ?? "") ? Number(written) : undefined;
  const result = read({ log, report: file("json"), exit });
  if (exit === undefined)
    result.problems.unshift("it was cut off before its end");
  return { script, ...result };
}

const count = (number, one, many) => `${number} ${number === 1 ? one : many}`;
const block = (names) => ["```text", ...names, "```"];

export function windowsTests(folder, listText, { split = false } = {}) {
  const { known, flaky } = readList(listText);
  const required = split ? splitParts : parts;
  const results = required.map((part) => readPart(folder, part));
  const problems = results.flatMap(({ script, problems }) =>
    problems.map((problem) => `${script}: ${problem}`),
  );
  const failures = [
    ...new Set(results.flatMap(({ failures }) => failures)),
  ].sort();
  const failed = new Set(failures);
  const fresh = failures.filter((name) => !known.has(name) && !flaky.has(name));
  const left = results.flatMap(({ left = [] }) => left);
  const skipped = [...left, ...results.flatMap(({ skipped = [] }) => skipped)];
  const wasSkipped = (key) => {
    const [target, name] = key.split(": ");
    return skipped.some(
      (record) =>
        record.name === name &&
        (record.rerun
          ? record.rerun === target
          : describesProgram(target, record.header)),
    );
  };
  // A name of a part that has no end may only be unseen.
  const gone = problems.length
    ? []
    : [...known].filter((name) => !failed.has(name) && !wasSkipped(name));
  const unsteady = failures.filter((name) => flaky.has(name));
  const rust = results.filter(({ script }) => script.startsWith("test:rust"));
  const rustCounts = rust.some(({ skipUnknown }) => skipUnknown)
    ? "Rust cases: ran and did nothing counts are unknown."
    : `Rust cases: ${rust.reduce((sum, { ran = 0 }) => sum + ran, 0)} ran, ${left.length} did nothing here.`;

  const total = `${count(failures.length, "test fails", "tests fail")} on Windows${
    problems.length ? " in what did run" : ""
  }, ${unsteady.length} of them known to come and go`;
  const verdict = [
    ...(problems.length ? ["The run is not complete"] : []),
    ...(fresh.length || !problems.length
      ? [fresh.length ? `${fresh.length} new` : "nothing new"]
      : []),
    problems.length ? "gone names not judged" : `${gone.length} gone`,
  ].join(", ");

  const text = [
    `# Windows unit tests: ${verdict}`,
    "",
    `${total}.`,
    "",
    rustCounts,
    "",
    "Did nothing counts Rust cases that returned early with a reason. Incomplete parts show only results received so far.",
    "",
    "| Part of `bun run test` | Ran | Passed | Did nothing | Rust ignored | Vitest skipped or todo | Failed | Complete |",
    "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ...results.map(
      ({
        script,
        ran,
        passed,
        left = [],
        ignored,
        skipUnknown,
        vitestSkipped,
        failures,
        problems,
      }) =>
        `| ${script} | ${skipUnknown ? "unknown" : (ran ?? "-")} | ${skipUnknown ? "unknown" : passed} | ${skipUnknown ? "unknown" : ran === undefined ? "-" : left.length} | ${ignored ?? "-"} | ${vitestSkipped ?? "-"} | ${failures.length} | ${problems.length ? "no" : "yes"} |`,
    ),
    ...(problems.length
      ? ["", "## Not complete", "", ...problems.map((line) => `- ${line}`)]
      : []),
    ...(fresh.length ? ["", "## New", "", ...block(fresh)] : []),
    ...(left.length
      ? [
          "",
          "## Did nothing here",
          "",
          ...block(
            left.map(
              ({ name, reason, header, rerun }) =>
                `${rerun ?? header.trim()}: ${name}: ${reason}`,
            ),
          ),
        ]
      : []),
    ...(gone.length
      ? [
          "",
          "## Gone",
          "",
          "No longer red, renamed or removed. Take them off `scripts/ci/windows/known-failures.txt`, or move those that come and go to their own part of it.",
          "",
          ...block(gone),
        ]
      : []),
  ].join("\n");

  // The annotation has room for a few names; the summary has them all.
  const some = (title, names) =>
    names.length
      ? [
          `${title}:`,
          ...names.slice(0, 10),
          ...(names.length > 10 ? [`and ${names.length - 10} more`] : []),
        ]
      : [];
  const red = problems.length > 0 || fresh.length > 0;
  return {
    code: problems.length ? 1 : fresh.length ? NEW_FAILURES : 0,
    text,
    failures,
    annotation: {
      level: red ? "error" : gone.length ? "warning" : "notice",
      title: `Windows unit tests: ${verdict}`,
      message: [
        `${total}.`,
        ...some("Not complete", problems),
        ...some("New", fresh),
        ...some("Gone", gone),
      ].join("\n"),
    },
  };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const args = process.argv.slice(2);
  const split = args[0] === "--split";
  const [folder, list = LIST, ...rest] = split ? args.slice(1) : args;
  if (!folder || rest.length || !existsSync(folder))
    throw new Error(
      "usage: windows-tests.mjs [--split] <folder of the run> [<list>]",
    );
  const { code, text, failures, annotation } = windowsTests(
    folder,
    readFileSync(list, "utf8"),
    { split },
  );
  writeFileSync(
    join(folder, "failures.txt"),
    failures.map((name) => `${name}\n`).join(""),
  );
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`);
  if (process.env.GITHUB_ACTIONS) {
    const { level, title, message } = annotation;
    const escaped = message
      .replaceAll("%", "%25")
      .replaceAll("\r", "%0D")
      .replaceAll("\n", "%0A");
    // The title takes no colon or comma of its own.
    const property = title.replaceAll(":", "%3A").replaceAll(",", "%2C");
    console.log(`::${level} title=${property}::${escaped}`);
  }
  process.exitCode = code;
}
