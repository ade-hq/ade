#!/usr/bin/env bash
set -euo pipefail

head=15a778e54325bb1fa4463b6ee374717d151a29de
base=7d3466f6343ac44b7504b7973346231c6ac5bb36
report=artifacts/review
menu_title='Restart says why it waits, and runs in the same menu once the session is ready$'
stop_title='«Агенты» and the board say why each agent stopped, en-390$'
mkdir -p "$report"

if ! git cat-file -e "$base^{commit}"; then
  git fetch --no-tags origin "$base"
fi
git diff --exit-code "$base" "$head" -- package.json bun.lock
git diff --exit-code "$base" "$head" -- ui/e2e/role-tab.spec.ts ui/e2e/stop-reasons.spec.ts

failed=0
repeat_case() {
  local label=$1 spec=$2 title=$3 commit
  commit=$(git rev-parse HEAD)
  printf '\n%s on %s\n' "$label" "$commit"
  if ! bash scripts/browser-e2e.sh --project=webkit --workers=1 --retries=0 \
    --repeat-each=20 --trace=retain-on-failure --reporter=json \
    --output="$report/traces-$label" "$spec" --grep "$title" \
    > "$report/$label.json"; then
    failed=1
  fi
  if ! jq -c --arg label "$label" --arg commit "$commit" '
    [.suites[] | .. | objects | select(has("results") and has("expectedStatus")) | .results[]] as $results
    | {label: $label, commit: $commit, total: ($results | length),
       counts: ($results | group_by(.status) | map({(.[0].status): length}) | add // {}),
       errors: [$results[] | select(.status != "passed") | .errors[]? | {message, location}]}
  ' "$report/$label.json" > "$report/$label-summary.json"; then
    failed=1
    return
  fi
  jq 'del(.errors)' "$report/$label-summary.json"
  jq -e '.total == 20' "$report/$label-summary.json" > /dev/null || failed=1
}

git switch --detach "$head"
bun run build
repeat_case menu-head ui/e2e/role-tab.spec.ts "$menu_title"
repeat_case stops-head ui/e2e/stop-reasons.spec.ts "$stop_title"

git switch --detach "$base"
bun run build
repeat_case menu-base ui/e2e/role-tab.spec.ts "$menu_title"

jq -s 'map(del(.errors))' "$report/"*-summary.json
exit "$failed"
