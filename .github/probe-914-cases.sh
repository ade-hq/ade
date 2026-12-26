#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=da6df61f6d8591cc6db7afcbded3d71a13398a94
base=c7c87a542bf632670d88820d8eed0359569a6997
case_file=ui/e2e/new-project-account.spec.ts
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e ui/e2e-phone crates
printf '%s\n' "$candidate" | tee "$report/candidate.txt"
node scripts/check-browser-cases.mjs "$base" "$candidate" |
  tee "$report/browser-cases.md"

browser() {
  local log=$1 status=0
  shift
  bun run e2e:browser --project=chromium --workers=1 --retries=0 \
    --reporter=list "$case_file" --grep "$1" 2>&1 | tee "$report/$log.log" || status=$?
  if (( status != 0 )) && [[ -d artifacts/browser ]]; then
    mkdir -p "$report/failures/$log"
    find artifacts/browser -name error-context.md -exec cp --parents {} "$report/failures/$log/" \;
  fi
  return "$status"
}

trap 'git restore --source=HEAD -- ui/src' EXIT
checks=0
bun run build
browser chromium ADE-914 || checks=1
grep -Eq '^[[:space:]]+7 passed' "$report/chromium.log" || checks=1

git restore --source=767465495aee381dd82c52c053c70050d771cb65 -- ui/src
bun run build
if browser chromium-before 'ADE-914 switching the payment kind'; then
  checks=1
fi
grep -Eq '^[[:space:]]+1 failed' "$report/chromium-before.log" || checks=1
grep -Fq 'toBeChecked() failed' "$report/chromium-before.log" || checks=1
exit "$checks"
