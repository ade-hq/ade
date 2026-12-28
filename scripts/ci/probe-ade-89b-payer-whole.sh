#!/usr/bin/env bash
set -euo pipefail
arm=${1:?specify product or baseline}
case "$arm" in
  product|baseline|without-freshness) ;;
  *) exit 2 ;;
esac
case "${2:?specify prepare or prove}" in
  prepare)
    if [[ "$arm" == baseline ]]; then
      git restore --source=58f0478278bb895f0abbe2d2e4a04ec48dadf9ac -- ui/src/core/{RoleTabHeader.tsx,legacy-launch.ts,launch-account.ts,FullLimitConfirmation.tsx,ProjectTerminals.tsx}
    elif [[ "$arm" == without-freshness ]]; then
      git restore --source=ae18df73e696b6d6b17cace45b7ad7b8aa0885b8 -- ui/src/core/{RoleTabHeader.tsx,legacy-launch.ts,launch-account.ts}
    fi
    exit 0
    ;;
  prove) ;;
  *) exit 2 ;;
esac
case "$arm" in
  product) pattern='89b payer (review|freshness):' ;;
  baseline) pattern='89b payer review:' ;;
  without-freshness) pattern='89b payer freshness:' ;;
esac
status=0
bash scripts/browser-e2e.sh 'ui/e2e/(start-account|full-limit).spec.ts' \
  --project="$ENGINE" --grep "$pattern" --retries=0 \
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
const arm = process.env.PROOF_ARM;
const product = arm === "product";
assert.equal(cases.length, { product: 15, baseline: 13, "without-freshness": 2 }[arm]);
assert.equal(process.env.TEST_EXIT, product ? "0" : "1");
const failures = [
  [/stable terminal updates/, /Terminal updates leave the account lookup count unchanged/],
  [/a stale plan preview/, /A stale plan preview cannot confirm Restart/],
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
