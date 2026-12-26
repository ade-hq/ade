#!/usr/bin/env bash
# Probe for the window of ADE-946, on its own branch only.
set -uo pipefail
names='full list offers another|made while its accounts are full|names the only account that can charge|starts on the account that can charge|check of extra charges|start form says whose|just signed in to is asked|empty account plan lets'
browser() { bash scripts/browser-e2e.sh --retries=0 --reporter=list "$@"; }
case $PART in
unit) bun run test:ui ;;
cases) browser --project=chromium --grep "$names" ui/e2e/new-project.spec.ts ui/e2e/sign-in-check.spec.ts ;;
red)
  git checkout -q "$BASE" -- ui/src || exit 1
  bun run build || exit 1
  browser --project=chromium --grep "$names" ui/e2e/new-project.spec.ts ui/e2e/sign-in-check.spec.ts > red.log 2>&1
  cat red.log
  # The old card of a picked account is the one that has to pass.
  grep -q '7 failed' red.log && grep -q '1 passed' red.log
  ;;
red_words)
  # The two cases that this round changed, on the window before it.
  git checkout -q 1c8a58b9b -- ui/src || exit 1
  bun run build || exit 1
  browser --project=chromium --grep "made while its accounts are full|start form says whose" ui/e2e/new-project.spec.ts > red.log 2>&1
  cat red.log
  grep -q '2 failed' red.log
  ;;
shared)
  # The other forms that use the same field of the account.
  browser ui/e2e/chosen-account.spec.ts ui/e2e/handover.spec.ts ui/e2e/role-form-layout.spec.ts \
    ui/e2e/add-role.spec.ts ui/e2e/roster-start.spec.ts ui/e2e/opencode-start.spec.ts ui/e2e/pick-policy.spec.ts
  ;;
wizard-*) browser --fully-parallel --shard="${PART#wizard-}/6" ui/e2e/new-project.spec.ts ;;
start-*) browser --fully-parallel --shard="${PART#start-}/6" ui/e2e/start-account.spec.ts ;;
signin) browser ui/e2e/sign-in-check.spec.ts ui/e2e/local-role-tab.spec.ts ;;
frames-*)
  cat scripts/ci/probe-frames.txt >> ui/e2e/new-project.spec.ts
  cat scripts/ci/probe-frames-row.txt >> ui/e2e/sign-in-check.spec.ts
  browser --project=chromium --grep "frames946 .* ${PART#frames-}\$" ui/e2e/new-project.spec.ts ui/e2e/sign-in-check.spec.ts
  ;;
esac
