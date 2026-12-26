#!/usr/bin/env bash
# Probe for the window of ADE-946, on its own branch only.
set -uo pipefail
names='full list offers another|made while its accounts are full|names the only account that can charge|starts on the account that can charge|check of extra charges|empty account plan lets'
browser() { bash scripts/browser-e2e.sh --retries=0 --reporter=list "$@"; }
case $PART in
unit) bunx vitest run --config ui/vite.config.ts ;;
cases) browser --project=chromium --grep "$names" ui/e2e/new-project.spec.ts ;;
red)
  git checkout -q "$BASE" -- ui/src || exit 1
  bun run build || exit 1
  browser --project=chromium --grep "$names" ui/e2e/new-project.spec.ts > red.log 2>&1
  cat red.log
  # The old card of a picked account is the one that has to pass.
  grep -q '5 failed' red.log && grep -q '1 passed' red.log
  ;;
wizard-*) browser --shard="${PART#wizard-}/4" ui/e2e/new-project.spec.ts ;;
start-*) browser --shard="${PART#start-}/4" ui/e2e/start-account.spec.ts ;;
frames-*)
  cat scripts/ci/probe-frames.txt >> ui/e2e/new-project.spec.ts
  browser --project=chromium --grep "frames946 .* ${PART#frames-}\$" ui/e2e/new-project.spec.ts
  ;;
esac
