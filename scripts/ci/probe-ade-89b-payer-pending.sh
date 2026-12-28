#!/usr/bin/env bash
set -euo pipefail
arm=${1:?specify product or baseline}
case "$arm" in
  product|baseline|without-memo) ;;
  *) exit 2 ;;
esac
case "${2:?specify prepare or prove}" in
  prepare)
    if [[ "$arm" == baseline ]]; then
      git restore --source=8753b729d352c15ae54c3db3f61c71d56aebd755 -- ui/src/core/{RoleTabHeader.tsx,launch-account.ts}
    elif [[ "$arm" == without-memo ]]; then
      git restore --source=ae18df73e696b6d6b17cace45b7ad7b8aa0885b8 -- ui/src/core/{RoleTabHeader.tsx,legacy-launch.ts}
    fi
    exit 0
    ;;
  prove) ;;
  *) exit 2 ;;
esac
case "$arm" in
  product) pattern='89b payer (review|freshness):|The menu starts nothing until the core names the account|both session menu actions name the cost of their own preview account' ;;
  baseline) pattern='a newer pending plan request takes precedence' ;;
  without-memo) pattern='stable terminal updates leave the open menu' ;;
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
  for (const line of result.stdout) console.log(line.text);
  for (const error of result.errors) console.log(error.message);
}
const arm = process.env.PROOF_ARM;
const product = arm === "product";
const webkit = process.env.ENGINE === "webkit";
assert.equal(cases.length, product ? (webkit ? 18 : 17) : 1);
assert.equal(process.env.TEST_EXIT, product ? "0" : "1");
for (const { title, results: [result] } of cases) {
  assert.equal(result.status, product ? "passed" : "failed", title);
  if (!product)
    assert.match(
      result.errors.map(({ message }) => message).join("\n"),
      process.env.PROOF_ARM === "without-memo"
        ? /Terminal updates leave the account lookup count unchanged/
        : /A newer plan request keeps Restart disabled/,
      title,
    );
}
NODE
