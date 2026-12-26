#!/usr/bin/env bash
# Probe for the window of ADE-946, on its own branch only.
set -uo pipefail
new='Its start is off until the reset'
browser() { bash scripts/browser-e2e.sh --retries=0 --reporter=list "$@"; }
case $PART in
case) browser --project=chromium --repeat-each=3 --grep "$new" ui/e2e/start-account.spec.ts ;;
red)
  git checkout -q "$BASE" -- ui/src || exit 1
  bun run build || exit 1
  browser --project=chromium --grep "$new" ui/e2e/start-account.spec.ts > red.log 2>&1
  cat red.log
  grep -q '1 failed' red.log && grep -q 'Expected: disabled' red.log
  ;;
frames)
  cat scripts/ci/probe-frames.txt >> ui/e2e/start-account.spec.ts
  browser --project=chromium --grep "frames946 row" ui/e2e/start-account.spec.ts
  ;;
roster) browser ui/e2e/roster-start.spec.ts ui/e2e/chosen-account.spec.ts ui/e2e/add-role.spec.ts ui/e2e/opencode-start.spec.ts ;;
start-*) browser --fully-parallel --shard="${PART#start-}/6" ui/e2e/start-account.spec.ts ;;
esac
