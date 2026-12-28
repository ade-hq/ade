import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { stripVTControlCharacters } from "node:util";
import { requireEachTestOnce } from "./rust-tests.mjs";

const [folder] = process.argv.slice(2);
assert.ok(folder, "Pass the directory of downloaded measurement receipts");
const read = (...path) => readFileSync(join(folder, ...path), "utf8");
const json = (...path) => JSON.parse(read(...path));

function requireSameNames(before, after, subject) {
  const counts = (list) => {
    const result = new Map();
    for (const key of list) result.set(key, (result.get(key) ?? 0) + 1);
    return result;
  };
  const oldNames = counts(before);
  const newNames = counts(after);
  const differences = [...new Set([...oldNames.keys(), ...newNames.keys()])]
    .map((name) => [name, oldNames.get(name) ?? 0, newNames.get(name) ?? 0])
    .filter(([, old, current]) => old !== current);
  assert.equal(
    differences.length,
    0,
    `${subject}: changed multiplicities (name, before, after)\n${differences.map((row) => row.join("\t")).join("\n")}`,
  );
  console.log(`${subject}: ${before.length} entries with equal multiplicity`);
}

function programCases(body, receipt) {
  const runs = [...body.matchAll(/^running (\d+) tests?$/gm)];
  if (!runs.length) return { announced: undefined, cases: [] };
  const announced = Number(runs[0][1]);
  const summary = [...body.matchAll(/^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured;/gm)].at(-1);
  assert.ok(summary, `${receipt}: unfinished program`);
  assert.equal(summary.slice(1).map(Number).reduce((sum, count) => sum + count, 0), announced, `${receipt}: incomplete result`);
  const names = Array.from(body.slice(0, summary.index).matchAll(
    /^test (.+?)(?: - should panic)? \.\.\. (?:ok|FAILED|ignored)(?:,.*)?$/gm,
  ), ([, name]) => name);
  // Some cases launch their own executable with one selected test and print its output.
  // The parent completion for that same case is the second line with that name.
  const cases = runs.length === 1 ? names : [...new Set(names)];
  assert.equal(cases.length, announced, `${receipt}: wrong number of case names`);
  return { announced, cases };
}

function rustPrograms(log, receipt, { listsBeforeRun = false } = {}) {
  const plain = stripVTControlCharacters(log).replaceAll("\r", "");
  const starts = Array.from(
    plain.matchAll(/^ {5}Running (.+) \(([^\n]+)\)$|^ {3}Doc-tests (\S+)$/gm),
  );
  const programs = new Map();
  for (const [index, start] of starts.entries()) {
    const [, target, executable, doc] = start;
    const binary = executable?.split(/[/\\]/).at(-1)
      ?.replace(/-[0-9a-f]{8,}(?:\.exe)?$/, "")
      .replace(/\.exe$/, "");
    const name = doc
      ? `Doc-tests ${doc}`
      : `${target.replaceAll("\\", "/")} (${binary})`;
    const body = plain.slice(start.index + start[0].length, starts[index + 1]?.index);
    const { announced, cases } = programCases(body, `${receipt}: ${name}`);
    if (listsBeforeRun && announced === undefined) continue;
    assert.ok(!programs.has(name), `${receipt}: repeated Rust executable ${name}`);
    programs.set(name, cases);
  }
  assert.ok(programs.size, `${receipt}: no Rust test executable started`);
  return programs;
}

function linux(arm, suite) {
  const artifact = `linux-${arm}-${suite}`;
  const { whole, selected } = json(artifact, "linux-list.json");
  assert.ok(whole.length && selected.length, `${artifact}: empty libtest selection`);
  const programs = rustPrograms(read(artifact, "linux-unit.log"), artifact, {
    listsBeforeRun: true,
  });
  assert.equal(programs.size, 1, `${artifact}: expected one Rust library executable`);
  const [cases] = programs.values();
  requireSameNames(selected, cases, artifact);
  return { whole, selected };
}

const oldControl = linux("before", "core-control");
const control = linux("after", "core-control");
const accountPlan = linux("after", "core-control-account-plan");
requireSameNames(oldControl.whole, control.whole, "Linux plain library catalogue");
requireSameNames(oldControl.whole, accountPlan.whole, "Linux plain library catalogue (second part)");
requireEachTestOnce(oldControl.selected, {
  control: control.selected,
  "control account plan": accountPlan.selected,
});

const oldTasks = linux("before", "loopback-tasks");
const oldStanding = linux("before", "loopback-standing");
const tasks = linux("after", "loopback-tasks");
const standing = linux("after", "loopback-standing");
const third = linux("after", "loopback-account-plan");
for (const part of [oldStanding, tasks, standing, third])
  requireSameNames(oldTasks.whole, part.whole, "Linux loopback library catalogue");
requireEachTestOnce([...oldTasks.selected, ...oldStanding.selected], {
  tasks: tasks.selected,
  standing: standing.selected,
  "loopback account plan": third.selected,
});
console.log("Linux control and loopback shares contain each baseline name once");

function rustReceipt(artifact, id) {
  assert.match(read(artifact, `${id}.exit`).trim(), /^\d+$/, `${artifact}: no exit code for ${id}`);
  const programs = rustPrograms(read(artifact, `${id}.log`), `${artifact}/${id}`);
  return [...programs].flatMap(([target, cases]) => [
    JSON.stringify([target]),
    ...cases.map((name) => JSON.stringify([target, name])),
  ]);
}

function vitest(artifact) {
  assert.match(read(artifact, "1-ui.exit").trim(), /^\d+$/);
  const log = read(artifact, "1-ui.log");
  assert.ok(log.length, `${artifact}: empty Vitest log`);
  const { testResults } = json(artifact, "1-ui.json");
  return testResults.flatMap(({ name, assertionResults }) =>
    assertionResults.map(({ ancestorTitles, title }) =>
      JSON.stringify([name.replaceAll("\\", "/").replace(/^.*\/ui\//, "ui/"), ancestorTitles, title]),
    ),
  );
}

const windowsBefore = rustReceipt("windows-workspace-before", "2-rust");
const windowsAfter = [
  ...["2-rust", "7-rust-libraries", "8-rust-docs"].flatMap((id) =>
    rustReceipt("windows-workspace-after", id),
  ),
  ...rustReceipt("windows-core-after", "6-core-library"),
];
assert.equal(new Set(windowsBefore).size, windowsBefore.length, "Repeated Windows workspace entry before the split");
assert.equal(new Set(windowsAfter).size, windowsAfter.length, "Repeated Windows workspace entry after the split");
requireSameNames(windowsBefore, windowsAfter, "Windows plain workspace executables and tests");
requireSameNames(vitest("windows-workspace-before"), vitest("windows-workspace-after"), "Windows Vitest");
for (const [artifact, id] of [
  ["windows-loopback", "3-loopback"],
  ["windows-loopback", "4-desktop"],
  ["windows-standing", "5-loopback-standing"],
]) rustReceipt(artifact, id);

const outcomes = JSON.parse(process.env.MEASUREMENT_RESULTS);
for (const [job, { result }] of Object.entries(outcomes))
  assert.equal(result, "success", `${job}: incomplete measurement`);
