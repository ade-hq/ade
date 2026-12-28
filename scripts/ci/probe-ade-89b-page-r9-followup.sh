#!/usr/bin/env bash
set -euo pipefail
arm=$1
mode=$2

case "$arm" in
  product)
    if [ "$mode" = prove ]; then
      bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts ui/e2e/role-tab.spec.ts \
        --project="$ENGINE" --grep 'a question opened during a press checks charges before confirming|Replace ignores a press across changed charges on the same account' \
        --retries=0 --reporter=list | tee product.log
      grep -Eq '^[[:space:]]*2 passed' product.log
    else
      test "$mode" = prepare
    fi
    exit
    ;;
  without-pending-veto)
    spec=start-account
    file=ui/src/core/RoleTabHeader.tsx
    pattern='a question opened during a press checks charges before confirming'
    message='A question opened during a press cannot confirm'
    ;;
  without-replacement-cost)
    spec=role-tab
    file=ui/src/core/HandoverPanel.tsx
    pattern='Replace ignores a press across changed charges on the same account'
    message='A cost change during the press sends no replacement'
    ;;
  *) exit 2 ;;
esac

if [ "$mode" = prepare ]; then
  revision=00be5c2adcfcfd51b73b6f5906084248835129f1
  git show --format= "$revision" -- "$file" | git apply --reverse
  exit
fi
test "$mode" = prove
expected=1
status=0
bash scripts/browser-e2e.sh "ui/e2e/$spec.spec.ts" --project="$ENGINE" \
  --grep "$pattern" --retries=0 --reporter=json > control.json || status=$?
test "$status" -eq 1
node --input-type=module - "$expected" "$message" <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [count, assertion] = process.argv.slice(2);
const report = JSON.parse(readFileSync("control.json", "utf8"));
const cases = [];
function readSuite(suite) {
  for (const spec of suite.specs ?? []) {
    for (const test of spec.tests) cases.push({ title: spec.title, results: test.results });
  }
  for (const child of suite.suites ?? []) readSuite(child);
}
assert.deepEqual(report.errors, []);
for (const suite of report.suites) readSuite(suite);
assert.equal(cases.length, Number(count));
for (const { title, results } of cases) {
  assert.equal(results.length, 1);
  const [result] = results;
  assert.equal(result.status, "failed", title);
  assert.ok(result.errors.some((error) => error.message?.includes(assertion)), title);
  console.log(`${title}: failed at ${assertion}`);
  for (const entry of [...result.stderr, ...result.stdout]) {
    if (entry.text?.includes("[pageerror]")) console.log(entry.text.trim());
  }
}
NODE
