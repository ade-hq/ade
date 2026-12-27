#!/usr/bin/env bash
set -euo pipefail

spec=ui/e2e/roster-start.spec.ts
output=artifacts/ade-1021-wrong-warnings
mkdir -p "$output"
trap 'git restore -- "$spec"' EXIT

launch='Start describes the cost of the preview account in the row and tab \(ru\)'
opencode='the OpenCode cost hint uses the model for the next launch on the row and tab'

check_red() {
  local place=$1 form=$2 pattern=$3 assertion=$4 report
  report="$output/$place-$form.json"
  git restore -- "$spec" || return
  node scripts/ci/ade-1021-wrong-warning.mjs "$place" "$form" || return
  if bash scripts/browser-e2e.sh --project=chromium --workers=1 --retries=0 \
    --reporter=json --grep "$pattern" "$spec" > "$report"; then
    echo "Unexpected pass: $place $form"
    return 1
  fi
  if ! jq -e --arg assertion "$assertion" '
    .stats.unexpected == 1 and .stats.expected == 0 and .stats.flaky == 0 and .stats.skipped == 0
    and any(.. | objects | .stdout? // empty | .[] | .text? // empty;
      contains("ADE-1021 wrong account was rendered:") and contains("Other subscription"))
    and any(.. | objects | .message? // empty | gsub("\u001b\\[[0-9;]*m"; "");
      contains($assertion) and contains("toHaveCount")
      and test("Expected:\\s+0") and test("Received:\\s+1"))
  ' "$report" >/dev/null; then
    echo "The wrong-account assertion was not reached: $place $form"
    return 1
  fi
  echo "$place $form: the wrong account triggered the absence assertion"
}

status=0
for form in possible unknown; do
  check_red no-extra "$form" "$launch" 'the row names the chosen account' || status=1
  check_red oauth-none "$form" "$launch" 'the tab gives the same cost hint' || status=1
  check_red switched-account "$form" "$launch" 'toHaveCount' || status=1
  check_red opencode-row "$form" "$opencode" 'the row uses the model for the next launch' || status=1
  check_red opencode-tab "$form" "$opencode" 'the tab uses the model for the next launch' || status=1
done
check_red oauth-possible unknown "$launch" 'the tab gives the same cost hint' || status=1
exit "$status"
