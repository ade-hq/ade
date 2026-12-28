#!/usr/bin/env bash
set -euo pipefail
status=0
bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project="$ENGINE" \
  --grep 'ADE-1092|ADE-913 Start goes after five seconds' --retries=0 \
  --workers=2 --reporter=json > baseline.json || status=$?
test "$status" -eq 1
node --input-type=module - <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const report = JSON.parse(readFileSync("baseline.json", "utf8"));
assert.deepEqual(report.errors, []);
const cases = [];
function readSuite(suite) {
  for (const spec of suite.specs ?? []) {
    for (const test of spec.tests) cases.push({ title: spec.title, results: test.results });
  }
  for (const child of suite.suites ?? []) readSuite(child);
}
for (const suite of report.suites) readSuite(suite);
const expected = [
  ["Show output stays under the pointer when charges are", "Show output stays under the pointer", 3],
  ["stopped buttons keep their boxes without a press", "Both stopped buttons stay put when the answer arrives", 2],
  ["already open output stays", "The open output stays under the finger", 1],
  ["stopped Start waits for its account", "No Start before the payer answer", 1],
  ["palette cannot start a stopped agent", "The palette sends no Start before the payer answer", 1],
  ["stopped Start in agents", "Stopped Start in agents sends nothing before the payer answer", 1],
  ["stopped Start in common list", "Stopped Start in common list sends nothing before the payer answer", 1],
  ["stopped Start in overview", "Stopped Start in overview sends nothing before the payer answer", 1],
  ["the cost fallback immediately after an error", "A payer error shows the cost fallback", 1],
  ["a core without account lookup", "An older core shows the cost fallback", 1],
  ["Start goes after five seconds", "Start before five seconds sends nothing", 1],
  ["already known account keeps Start live", undefined, 1],
];
assert.equal(cases.length, expected.reduce((count, [, , n]) => count + n, 0));
let proved = true;
for (const [name, assertion, count] of expected) {
  const matches = cases.filter(({ title }) => title.includes(name));
  assert.equal(matches.length, count, name);
  for (const { title, results } of matches) {
    assert.equal(results.length, 1, title);
    const [result] = results;
    const correct = assertion
      ? result.status === "failed" && result.errors.some((error) => error.message?.includes(assertion))
      : result.status === "passed";
    if (!correct) proved = false;
    console.log(`${title}: ${correct ? assertion ?? "passed" : result.status + " at " + JSON.stringify(result.errors)}`);
  }
}
assert.ok(proved, "Every baseline case reached its named assertion");
NODE
