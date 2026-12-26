#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=6aa242028215f78299da4e2ff569dc5aee41af5d
source_file=ui/src/core/RoleTabHeader.tsx
roster_file=ui/e2e/roster-start.spec.ts
menu_file=ui/e2e/start-account.spec.ts
roster_case='the all-agents list names the cost of starting the lost agent'
menu_case='both session menu actions name the cost of their own preview account'
retry_case="the session menu still names the chosen paid account's cost after a refusal"

mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e
git rev-parse "$candidate" | tee "$report/candidate.txt"
node scripts/check-browser-cases.mjs e82077960d91a0538a441d3d7f0326ea761f6c48 HEAD |
  tee "$report/browser-cases.md"

browser() {
  local engine=$1 selection=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list --grep "$selection" "$@"
}

echo "::group::Intact WebKit geometry and frames"
bun run build
status=0
browser webkit "the paid Start hint fits|$roster_case|$menu_case" \
  "$roster_file" "$menu_file" 2>&1 | tee "$report/webkit.log" || status=$?
if [[ -d artifacts/browser ]]; then
  find artifacts/browser -type f -name 'ade-906-ru-*-start*.png' \
    -exec cp {} "$report/frames/" \;
  if (( status != 0 )); then
    cp -a artifacts/browser "$report/webkit-failure"
  fi
fi
echo "::endgroup::"
if (( status != 0 )); then exit "$status"; fi
grep -Eq '^[[:space:]]+5 passed' "$report/webkit.log"
for frame in 390 800 1440 390-tab 390-global 390-menu 800-menu; do
  if [[ "$frame" == *-* ]]; then
    path="ade-906-ru-${frame%%-*}-paid-start-${frame#*-}.png"
  else
    path="ade-906-ru-$frame-paid-start.png"
  fi
  test -s "$report/frames/$path"
done
test -s "$report/frames/ade-906-ru-390-overage-start.png"

echo "::group::Intact Chromium account and model cases"
browser chromium "Start describes the cost of the preview account|the OpenCode cost hint uses the model|$retry_case" \
  "$roster_file" "$menu_file" 2>&1 | tee "$report/chromium.log"
grep -Eq '^[[:space:]]+4 passed' "$report/chromium.log"
echo "::endgroup::"

red() {
  local rule=$1 file=$2 title=$3 before=$4 after=$5 message=$6 engine=${7:-webkit}
  local log="$report/$rule.log" result=0
  echo "::group::Remove $rule"
  git restore --source=HEAD -- "$source_file"
  node --input-type=module - "$source_file" "$before" "$after" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [path, before, after] = process.argv.slice(2);
const text = readFileSync(path, "utf8");
if (text.split(before).length !== 2) throw new Error(`Expected one ${before}`);
writeFileSync(path, text.replace(before, after));
JS
  bun run build
  browser "$engine" "$title" "$file" 2>&1 | tee "$log" || result=$?
  if (( result != 1 )) ||
    ! grep -Eq '^[[:space:]]+1 failed' "$log" ||
    [[ $(grep -Fc "Error: $message" "$log") != 1 ]]; then
    echo "Expected one failure at the named assertion for $rule"
    echo "::endgroup::"
    return 1
  fi
  echo "Proved $rule at its own assertion"
  echo "::endgroup::"
}

trap 'git restore --source=HEAD -- "$source_file"' EXIT
red all-agents-cost "$roster_file" "$roster_case" \
  'hintNote={props.startOnly ? startCost() : undefined}' \
  'hintNote={props.rosterStart ? startCost() : undefined}' \
  'the all-agents Start shows the cost'
red restart-session-cost "$menu_file" "$menu_case" \
  'hintNote={resumeOwn() ? undefined : menuCost("resume")}' \
  'hintNote={undefined}' \
  'Restart session names the cost of its own preview account'
red new-session-cost "$menu_file" "$menu_case" \
  'hintNote={menuCost("new")}' \
  'hintNote={undefined}' \
  'New session names the cost of its own preview account'
red refused-session-cost "$menu_file" "$retry_case" \
  '!naming(session) && launchAccount(session)' \
  '!(props.controls.pageError() && props.controls.roleRefusal("agent.relaunch", agent().role_id)) && !naming(session) && launchAccount(session)' \
  'an enabled action still describes the cost after a previous refusal' chromium
