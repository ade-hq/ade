#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == setup ]]; then
  case "${2:?}" in
    fixed) ;;
    trace)
      node --input-type=module <<'NODE'
import { readFileSync, writeFileSync } from "node:fs";

function edit(path, replacements) {
  let source = readFileSync(path, "utf8");
  for (const [before, after] of replacements) {
    if (source.split(before).length !== 2) throw new Error(`Trace site changed: ${before}`);
    source = source.replace(before, after);
  }
  writeFileSync(path, source);
}

edit("ui/src/shell/press.ts", [
  ["export function createPress() {", "export function createPress(trace?: (event: string, pressed: boolean, wait?: number) => void) {"],
  ["const endIn = (ms: number) => {", "const endIn = (ms: number, event: string) => {\n    trace?.(event, pressed(), ms);"],
  ["timer = setTimeout(() => setPressed(false), ms);", "timer = setTimeout(() => {\n      setPressed(false);\n      trace?.(event + ' timer fired', pressed(), ms);\n    }, ms);"],
  ["const lifted = () => endIn(CLICK_WAIT_MS);", "const lifted = () => endIn(CLICK_WAIT_MS, 'pointerup');"],
  ["const ended = () => endIn(0);", "const ended = (event: Event) => endIn(0, event.type);"],
  ["  return {\n    /** The form's", "  return {\n    pressed,\n    /** The form's"],
  ["      setPressed(true);", "      setPressed(true);\n      trace?.('begin', pressed());"],
]);
edit("ui/src/core/RoleTabHeader.tsx", [
  ["const press = createPress();", `const press = createPress((event, pressed, wait) => {
    console.info("ADE-1092 press", performance.now(), props.terminal.id, event, pressed, wait);
  });`],
  ["  const heldStartCostLine = press.hold(startCostLine);", `  const heldStartCostLine = press.hold(startCostLine);
  createEffect(
    () => [press.pressed(), startCostLine(), heldStartCostLine()] as const,
    ([pressed, live, held]) => {
      console.info("ADE-1092 press", performance.now(), props.terminal.id, "cost", { pressed, live, held });
    },
  );`],
]);
NODE
      ;;
    baseline)
      git restore --source=179fe9c91948140eb70fbabd2bd6403017bae0f7 --worktree -- \
        ui/src/core/ProjectTerminals.tsx ui/src/core/RoleTabHeader.tsx \
        ui/src/core/legacy-launch.ts ui/src/dialogue/dialogue.css ui/src/team/global-roster.css ;;
    regression)
      git restore --source=94e9685693ade507708e2290ce6c3de4cefb6a0e --worktree -- \
        ui/src/core/ProjectTerminals.tsx ui/src/core/RoleTabHeader.tsx \
        ui/src/core/legacy-launch.ts ui/src/dialogue/dialogue.css ui/src/team/global-roster.css ;;
  esac
  exit
fi

layout='Show output stays under the pointer when charges are possible at 390px|stopped Start in common list|a late saved Codex payer keeps the stopped buttons at 390px|a late plan and its silent preview'
if [[ ${1:-} == trace ]]; then
  status=0
  bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project=webkit \
    --grep "ADE-1092 ($layout|the palette cannot|a different saved Codex payer)" \
    --workers=1 --retries=0 --reporter=line 2>&1 | tee webkit-named.log || status=$?
  bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project=webkit \
    --grep 'ADE-1092 a plan cost change during the press' --repeat-each=5 \
    --workers=1 --retries=0 --reporter=line 2>&1 | tee webkit-press.log || status=$?
  grep -Eq '6 passed' webkit-named.log
  grep -Eq '5 passed' webkit-press.log
  exit "$status"
fi
press='the palette cannot|a different saved Codex payer|a plan cost change'
case "$ARM" in
  fixed) names="$layout|$press" ;;
  baseline) names="$press" ;;
  regression) names="$layout" ;;
esac
status=0
bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project="$ENGINE" \
  --grep "ADE-1092 ($names)" --workers=2 --retries=0 --reporter=json > named.json || status=$?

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

const checks = {
  regression: [
    ["Show output stays under the pointer when charges are possible at 390px", "toBeInViewport"],
    ["stopped Start in common list", "Start in common list keeps its box"],
    ["a late saved Codex payer keeps the stopped buttons at 390px", "toBeInViewport"],
    ["a late plan and its silent preview", "The fallback uses the first wait's deadline"],
  ],
  baseline: [
    ["the palette cannot", "The palette sends no Start before the payer answer"],
    ["a different saved Codex payer", "The changed Codex payer waits for a new press"],
    ["a plan cost change", "The cost change waits for a new Start press"],
  ],
};
const expected = arm === "fixed" ? [...checks.regression, ...checks.baseline] : checks[arm];
let correct = 0;
for (const [name, assertion] of expected) {
  const matches = cases.filter(({ title }) => title.includes(name));
  if (matches.length !== 1 || matches[0].results.length !== 1) {
    console.error(name, matches);
    continue;
  }
  const { title, results: [result] } = matches[0];
  const accepted = arm === "fixed"
    ? result.status === "passed"
    : result.status === "failed" && result.errors.some((error) => error.message?.includes(assertion));
  correct += Number(accepted);
  console.log(`${title}: ${accepted ? arm === "fixed" ? "passed" : assertion : result.status + " " + JSON.stringify(result.errors)}`);
}
console.log(`${correct} of ${expected.length} reached the expected result on ${arm}`);
assert.equal(cases.length, expected.length);
assert.equal(correct, expected.length);
assert.equal(Number(status), arm === "fixed" ? 0 : 1);
NODE
