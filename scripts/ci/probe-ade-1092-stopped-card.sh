#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == baseline ]]; then
  git restore --source=179fe9c91948140eb70fbabd2bd6403017bae0f7 --worktree -- \
    ui/src/core/ProjectTerminals.tsx ui/src/core/RoleTabHeader.tsx \
    ui/src/core/legacy-launch.ts ui/src/dialogue/dialogue.css
  exit
fi

# This run chooses the five-second case by name in both engines. The card keeps its normal tags.
sed -i '/"ADE-913 Start goes after five seconds/{n;s/{ tag: \["@chromium", "@nightly-webkit"\] }/{}/;}' \
  ui/e2e/start-account.spec.ts
status=0
bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project="$ENGINE" \
  --grep 'ADE-1092|ADE-913 Start goes after five seconds' --grep-invert 'ADE-1092 frame' \
  --workers=2 --retries=0 --reporter=json > named.json || status=$?

node --input-type=module - "$status" "$ARM" <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [status, arm] = process.argv.slice(2);
const report = JSON.parse(readFileSync("named.json", "utf8"));
assert.deepEqual(report.errors, []);
const cases = [];
function readSuite(suite) {
  for (const spec of suite.specs ?? []) {
    for (const test of spec.tests) cases.push({ title: spec.title, results: test.results });
  }
  for (const child of suite.suites ?? []) readSuite(child);
}
for (const suite of report.suites) readSuite(suite);

const controls = [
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
  ["a late plan and its silent preview", "The fallback uses the first wait's deadline", 1],
  ["a late saved Codex payer", "No Resume before the Codex payer", 2],
  ["a different saved Codex payer", "The changed Codex payer waits for a new press", 1],
  ["a plan cost change during the press", "toHaveCount", 1],
];
const total = controls.reduce((sum, [, , count]) => sum + count, 0);
assert.equal(cases.length, total, "named browser cases");
let correctCount = 0;
for (const [name, assertion, count] of controls) {
  const matches = cases.filter(({ title }) => title.includes(name));
  assert.equal(matches.length, count, name);
  for (const { title, results } of matches) {
    assert.equal(results.length, 1, title);
    const result = results[0];
    const expectedRed = arm === "baseline" && assertion;
    const correct = expectedRed
      ? result.status === "failed" && result.errors.some((error) => error.message?.includes(assertion))
      : result.status === "passed";
    correctCount += Number(correct);
    console.log(`${title}: ${correct ? expectedRed || "passed" : result.status + " " + JSON.stringify(result.errors)}`);
  }
}
console.log(`${correctCount} of ${total} reached the expected result on ${arm}`);
assert.equal(correctCount, total);
assert.equal(Number(status), arm === "baseline" ? 1 : 0);
NODE
