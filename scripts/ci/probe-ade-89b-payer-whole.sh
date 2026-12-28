#!/usr/bin/env bash
set -euo pipefail
arm=${1:?specify product or baseline}
case "$arm" in
  product|baseline) ;;
  *) exit 2 ;;
esac
case "${2:?specify prepare or prove}" in
  prepare)
    if [[ "$arm" == baseline ]]; then
      git restore --source=58f0478278bb895f0abbe2d2e4a04ec48dadf9ac -- ui/src/core/{RoleTabHeader.tsx,legacy-launch.ts,launch-account.ts,FullLimitConfirmation.tsx,ProjectTerminals.tsx}
    fi
    exit 0
    ;;
  prove) ;;
  *) exit 2 ;;
esac
status=0
bash scripts/browser-e2e.sh 'ui/e2e/(start-account|full-limit).spec.ts' \
  --project="$ENGINE" --grep '89b payer review:' --retries=0 \
  --workers=2 --reporter=json > payer.json || status=$?
PROOF_ARM="$arm" TEST_EXIT="$status" node --input-type=module - <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const report = JSON.parse(readFileSync("payer.json", "utf8"));
assert.deepEqual(report.errors, []);
const cases = [];
function readSuite(suite) {
  for (const spec of suite.specs ?? []) {
    for (const test of spec.tests) cases.push({ title: spec.title, results: test.results });
  }
  for (const child of suite.suites ?? []) readSuite(child);
}
for (const suite of report.suites) readSuite(suite);
for (const { title, results } of cases) {
  assert.equal(results.length, 1, title);
  const [result] = results;
  console.log(`${title}: ${result.status}`);
  for (const error of result.errors) console.log(error.message);
}
assert.equal(cases.length, 13);
const product = process.env.PROOF_ARM === "product";
assert.equal(process.env.TEST_EXIT, product ? "0" : "1");
const failures = [
  [/limit question/, /Limit confirmation names the conversation payer/],
  [/already under way/, /A changed conversation payer moves focus to Cancel/],
  [/menu warns/, /Restart names the conversation's payer before the account cost/],
  [/the planned payer check is (pending|timeout)/, /The palette opens the restart question while the payer is being checked/],
  [/palette warns|the unplanned payer check is timeout/, /Unknown payer disables Restart/],
  [/payer check is error/, /Restart shows the payer result or fallback before it can confirm/],
];
for (const { title, results: [result] } of cases) {
  if (product || /older core|planned new session/.test(title)) {
    assert.equal(result.status, "passed", title);
    continue;
  }
  assert.equal(result.status, "failed", title);
  const rule = failures.find(([name]) => name.test(title));
  assert.ok(rule, title);
  assert.match(result.errors.map(({ message }) => message).join("\n"), rule[1], title);
}
NODE
