#!/usr/bin/env bash
set -euo pipefail

mode=$1
base=0ad5dd2e04bc3320e5d6f585ca480253ea980d69
report=artifacts/review
spec=ui/e2e/start-account.spec.ts
case_filter='ADE-887 (a quick saved-account|a slow saved-account|a refused saved-account|a new saved-account)'
mkdir -p "$report"
cat .github/probe-887-frames.ts.txt >> "$spec"

e2e() {
  local engine=$1 label=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --trace=retain-on-failure --reporter=list --output="$report/$label" "$@" \
    2>&1 | tee "$report/$label.log"
}

if [[ "$mode" == chromium ]]; then
  bun run build
  e2e chromium chromium-fixed "$spec" ui/e2e/global-roster.spec.ts \
    --grep "$case_filter|a saved card with or without a model can retry|a failed account check offers Retry|keeps the targeted launch card visible when the pane clamps"
  grep -Eq '^[[:space:]]+6 passed' "$report/chromium-fixed.log"
  exit
fi

if [[ "$mode" == webkit ]]; then
  bun run build
  e2e webkit webkit-fixed "$spec" ui/e2e/global-roster.spec.ts \
    --grep "$case_filter|ADE-887 saved-account row keeps its height|keeps the targeted launch card visible when the pane clamps"
  grep -Eq '^[[:space:]]+6 passed' "$report/webkit-fixed.log"
  exit
fi

if [[ "$mode" == frames ]]; then
  bun run build
  e2e webkit frames-candidate "$spec" --grep 'ADE-887 frames candidate'
  grep -Eq '^[[:space:]]+4 passed' "$report/frames-candidate.log"
  exit
fi

git restore --source="$base" -- ui/src
bun run build
e2e webkit frames-baseline "$spec" --grep 'ADE-887 frames baseline'
grep -Eq '^[[:space:]]+4 passed' "$report/frames-baseline.log"

result=0
if e2e chromium chromium-baseline "$spec" --grep "$case_filter"; then
  result=2
fi
grep -Eq '^[[:space:]]+2 failed' "$report/chromium-baseline.log" || result=2
grep -Eq '^[[:space:]]+1 passed' "$report/chromium-baseline.log" || result=2
if e2e webkit webkit-baseline "$spec" --grep "$case_filter"; then
  result=2
fi
grep -Eq '^[[:space:]]+1 failed' "$report/webkit-baseline.log" || result=2
for log in chromium-baseline webkit-baseline; do
  grep -Fq 'toHaveCount(expected) failed' "$report/$log.log" || result=2
done
if [[ "$result" == 0 ]]; then
  echo 'The early Retry is caught in both engines. Immediate Retry on failure already passes.'
  exit 1
fi
exit "$result"
