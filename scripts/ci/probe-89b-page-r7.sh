#!/usr/bin/env bash
set -euo pipefail
arm=$1
mode=$2

open_form_cases='a replacement during a turn waits for a pause and is sent on the sandbox at 390px|an open picker follows the implicit account and keeps the draft at 390px'
case "$arm" in
  product)
    if [ "$mode" = open-form ]; then
      bash scripts/browser-e2e.sh ui/e2e/handover.spec.ts --project="$ENGINE" \
        --grep "$open_form_cases" --retries=0 --reporter=list | tee open-form.log
      grep -Eq '^[[:space:]]*2 passed' open-form.log
      if grep -Fq '[pageerror]' open-form.log; then
        exit 1
      fi
    else
      test "$mode" = prepare
    fi
    exit
    ;;
  without-form-initialization)
    source=f785d35e438130f20c340a4c74843db9b530819e
    spec=handover
    pattern="$open_form_cases"
    expected=2
    message='Заменить агента'
    ;;
  without-replacement-binding)
    revision=d314685f84ea35af0273cf0dc9a6ae41b574e54f
    spec=role-tab
    pattern='Replace refuses a changed payer when'
    expected=2
    message='Replace refuses the account changed before the press'
    ;;
  without-replacement-hold)
    source=d314685f84ea35af0273cf0dc9a6ae41b574e54f
    spec=role-tab
    pattern='Replace ignores a press across a change of payer'
    expected=1
    message='An account change during the press sends no replacement'
    ;;
  without-payer-hold)
    revision=5a4eb79145c763be2d3105bf54e183cf3c9120e6
    spec=start-account
    pattern='a press that begins while charges are checked cannot restart'
    expected=1
    message='The checking button stays disabled during the press'
    ;;
  without-charge-focus)
    revision=150e5d5fa7cf13f35dafdae1c16a93a2ce7c2eb2
    spec=start-account
    pattern='a new charge warning moves focus from Restart to Cancel'
    expected=1
    message='A changed cost moves focus to Cancel'
    ;;
  *) exit 2 ;;
esac

if [ "$mode" = prepare ]; then
  if [ -n "${source:-}" ]; then
    git restore --source="$source" -- ui/src/core/HandoverPanel.tsx
  else
    git show --format= "$revision" -- ui/src | git apply --reverse
  fi
  exit
fi

if [ "$arm" = without-form-initialization ]; then
  test "$mode" = open-form
else
  test "$mode" = prove
fi
status=0
bash scripts/browser-e2e.sh "ui/e2e/$spec.spec.ts" --project="$ENGINE" \
  --grep "$pattern" --retries=0 --reporter=json > control.json || status=$?
cat control.json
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
