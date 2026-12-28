#!/usr/bin/env bash
set -euo pipefail
status=0
bash scripts/browser-e2e.sh 'ui/e2e/(start-account|full-limit).spec.ts' \
  --project="$ENGINE" --grep '89b payer review:' --retries=0 \
  --workers=2 --reporter=json > baseline.json || status=$?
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
for (const { title, results } of cases) {
  assert.equal(results.length, 1, title);
  const [result] = results;
  console.log(`${title}: ${result.status}`);
  for (const error of result.errors) console.log(error.message);
}
assert.equal(cases.length, 10);
assert.equal(cases.filter(({ results }) => results[0].status === "passed").length, 1);
assert.ok(cases.find(({ title }) => title.includes("older core"))?.results[0].status === "passed");
assert.equal(cases.filter(({ results }) => results[0].status === "failed").length, 9);
NODE
test "$status" -eq 1
