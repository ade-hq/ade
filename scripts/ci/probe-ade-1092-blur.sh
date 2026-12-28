#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == setup ]]; then
  if [[ ${2:?} != original ]]; then exit; fi
  git restore --source=59148b454457c35fe0196b19a6cdeb882f3a8128 --worktree -- ui
  bash scripts/ci/probe-ade-1092-stopped-card.sh setup trace
  node --input-type=module <<'NODE'
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";

const path = "ui/e2e/start-account.spec.ts";
let source = readFileSync(path, "utf8");
const instrumented = execFileSync("git", ["show", "e7f561ea0:" + path], { encoding: "utf8" });
const helper = instrumented.match(/async function traceStoppedPress[\s\S]*?\n}\n\n/)?.[0];
assert.ok(helper);
const first = 'test(\n  "ADE-1092 a different saved Codex payer';
assert.ok(source.includes(first));
source = source.replace(first, helper.replace(
  '["pointerdown", "pointerup", "click"]',
  '["pointerdown", "pointerup", "pointercancel", "click", "blur", "focus"]',
) + first);
for (const title of [
  "ADE-1092 a different saved Codex payer",
  "ADE-1092 a plan cost change during the press",
]) {
  const begin = source.indexOf(title);
  const end = source.indexOf("\n);", begin);
  assert.ok(begin >= 0 && end > begin);
  let scene = source.slice(begin, end);
  const move = "    await page.mouse.move(";
  const release = "      await page.mouse.up();";
  assert.ok(scene.includes(move) && scene.includes(release));
  scene = scene.replace(move, "    await traceStoppedPress(page, start);\n" + move);
  scene = scene.replace(release, release + `
      await settled(page);
      console.info(
        "ADE-1092 press requests after release",
        await page.evaluate(() => performance.now()),
        await view.relaunches(),
      );`);
  source = source.slice(0, begin) + scene + source.slice(end);
}
writeFileSync(path, source);
NODE
  exit
fi

run() {
  bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project="$ENGINE" \
    --workers=2 --retries=0 "$@"
}

case "$ARM" in
  original)
    status=0
    run --grep 'ADE-1092 (Show output stays under the pointer when charges are possible at 390px|stopped Start in common list|a late saved Codex payer keeps the stopped buttons at 390px|a late plan and its silent preview|the palette cannot|a different saved Codex payer|a plan cost change during the press)' \
      --reporter=line --trace=retain-on-failure 2>&1 | tee original-set.log || status=$?
    run --grep 'ADE-1092 a plan cost change during the press' --repeat-each=20 \
      --reporter=line --trace=retain-on-failure 2>&1 | tee original-repeats.log || status=$?
    grep -E '([0-9]+ failed|[0-9]+ passed)' original-set.log
    grep -E '([0-9]+ failed|[0-9]+ passed)' original-repeats.log
    exit "$status"
    ;;
  wide)
    run --grep 'ADE-1092 stopped buttons keep their boxes without a press when charges are (none|possible) at 1200px' \
      --reporter=line 2>&1 | tee wide.log
    grep -Eq '2 passed' wide.log
    ;;
  blur-red)
    status=0
    run --grep 'ADE-1092 blur during Start' --reporter=json --trace=retain-on-failure > blur.json || status=$?
    node --input-type=module - "$status" <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const report = JSON.parse(readFileSync("blur.json", "utf8"));
const cases = [];
function read(suite) {
  for (const spec of suite.specs ?? [])
    for (const test of spec.tests) cases.push({ title: spec.title, results: test.results });
  for (const child of suite.suites ?? []) read(child);
}
for (const suite of report.suites) read(suite);
assert.deepEqual(report.errors, []);
assert.equal(cases.length, 3);
let corrected = 0;
for (const { title, results } of cases) {
  const [last] = results;
  const proves = results.length === 1 && last.status === "failed" &&
    last.errors.some((error) => error.message?.includes("A blurred press cannot launch on changed terms"));
  corrected += Number(proves);
  console.log(title, proves ? "reproduced an unwanted launch" : last.status);
  for (const error of last.errors) console.log(error.message);
}
console.log(`${corrected} of 3 reached the unwanted launch assertion`);
assert.equal(corrected, 3);
assert.equal(Number(process.argv[2]), 1);
NODE
    ;;
esac
