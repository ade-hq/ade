#!/usr/bin/env node
// Counts the cases of the Windows job of gate.yml from what its `bun run test` printed: how many
// ran, how many failed and how many have no result, also when the step was cut at its limit.
//   node scripts/ci/windows-cases.mjs <log>
// A case may start its own program again and pass that run's lines on: in a program that was cut
// they count for the case, so its numbers can be off by such a case.
// It judges nothing. windows-tests.yml runs every part to its end, and windows-tests.mjs compares
// the failures with the known ones.
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { linesOf, outcomesOf, programsOf } from "./windows-report.mjs";
import { parts } from "./windows-tests.mjs";

const { scripts } = JSON.parse(
  readFileSync(new URL("../../package.json", import.meta.url), "utf8"),
);

function countCargo(lines) {
  const programs = programsOf(lines);
  const counts = programs.map(outcomesOf);
  const sum = (key) => counts.reduce((total, count) => total + count[key], 0);
  const red = lines
    .map((line) => line.match(/^error: (?:doc)?test failed, .* `(.+)`$/)?.[1])
    .find(Boolean);
  return {
    ran: sum("ran"),
    failed: sum("failed"),
    ignored: sum("ignored"),
    skipProblems: counts.flatMap(({ skipProblem }, at) =>
      skipProblem ? [`${programs[at][0].trim()}: ${skipProblem}`] : [],
    ),
    left: counts.flatMap(({ left }, at) =>
      [...left].map(
        ([name, reason]) => `${programs[at][0].trim()}: ${name}: ${reason}`,
      ),
    ),
    lost: sum("lost"),
    // Without --no-fail-fast Cargo starts no program after the first red one.
    note: !programs.length
      ? "no test program started"
      : red && `stopped at \`${red}\`, the programs after it did not start`,
  };
}

function countVitest(lines) {
  const line = lines.findLast((text) => /^ +Tests {2}.*\(\d+\)$/.test(text));
  if (!line)
    return { ran: 0, failed: 0, ignored: 0, lost: 0, note: "no count printed" };
  const number = (word) =>
    Number(line.match(new RegExp(`(\\d+) ${word}\\b`))?.[1] ?? 0);
  const failed = number("failed");
  const ran = number("passed") + failed;
  const ignored = number("skipped") + number("todo");
  const all = Number(line.match(/\((\d+)\)$/)[1]);
  return { ran, failed, ignored, lost: all - ran - ignored };
}

export function windowsCases(log) {
  const lines = linesOf(log);
  // Bun prints the command of each part before it runs it.
  const starts = parts.map(({ script }) =>
    lines.indexOf(`$ ${scripts[script]}`),
  );
  const results = parts.map(({ script }, at) => {
    if (starts[at] < 0) return { script, note: "did not start" };
    const next = starts.slice(at + 1).find((start) => start >= 0);
    const own = lines.slice(starts[at], next);
    return {
      script,
      ...(script === "test:ui" ? countVitest(own) : countCargo(own)),
    };
  });
  const sum = (key) =>
    results.reduce((total, result) => total + (result[key] ?? 0), 0);
  const notes = results.filter(({ note }) => note);
  const left = results.flatMap(({ left = [] }) => left);
  const skipProblems = results.flatMap(({ skipProblems = [] }) => skipProblems);
  const ran = skipProblems.length ? "unknown number of" : sum("ran");
  return [
    `# Windows unit tests: ${ran} cases ran, ${sum("failed")} failed, ${sum("lost")} without a result${notes.length ? ", and programs that never started" : ""}`,
    "",
    `Rust cases that did nothing here: ${skipProblems.length ? "unknown" : left.length}.`,
    "",
    "| Part of `bun run test` | Ran | Failed | Without a result | Ignored |",
    "| --- | --- | --- | --- | --- |",
    ...results.map(
      ({
        script,
        ran = "-",
        failed = "-",
        lost = "-",
        ignored = "-",
        skipProblems = [],
      }) =>
        `| ${script} | ${skipProblems.length ? "unknown" : ran} | ${failed} | ${lost} | ${ignored} |`,
    ),
    ...(left.length ? ["", "~~~text", ...left, "~~~"] : []),
    ...(skipProblems.length
      ? ["", ...skipProblems.map((problem) => `- ${problem}`)]
      : []),
    ...(notes.length
      ? [
          "",
          "Cases that never started are in no number above:",
          "",
          ...notes.map(({ script, note }) => `- ${script}: ${note}`),
        ]
      : []),
  ].join("\n");
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const text = windowsCases(readFileSync(process.argv[2], "utf8"));
  console.log(text);
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${text}\n`);
}
