#!/usr/bin/env bash
set -euo pipefail

mode=$1
report=artifacts/review
spec=ui/e2e/start-account.spec.ts
roster=ui/e2e/global-roster.spec.ts
retry_cases='ADE-887 |a saved card with or without a model can retry|a failed account check offers Retry|keeps the targeted launch card visible when the pane clamps'
mkdir -p "$report"
bun run build

e2e() {
  local engine=$1 label=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --trace=retain-on-failure --reporter=list --output="$report/$label" "$@" \
    2>&1 | tee "$report/$label.log"
}

case "$mode" in
  chromium)
    e2e chromium chromium-group-80 "$spec" "$roster" ui/e2e/add-role.spec.ts \
      --grep "$retry_cases|the PM form names the only account by its token"
    grep -Eq '^[[:space:]]+8 passed' "$report/chromium-group-80.log"
    ;;
  webkit)
    e2e webkit webkit-group-80 "$spec" "$roster" --grep "$retry_cases"
    grep -Eq '^[[:space:]]+6 passed' "$report/webkit-group-80.log"
    ;;
  frames)
    cat .github/probe-887-frames.ts.txt >> "$spec"
    e2e webkit frames-candidate "$spec" --grep 'ADE-887 frames candidate'
    grep -Eq '^[[:space:]]+8 passed' "$report/frames-candidate.log"
    ;;
  *) exit 2 ;;
esac
