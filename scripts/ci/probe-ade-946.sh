#!/usr/bin/env bash
# Probe for the accounts page of ADE-946, on its own branch only.
set -uo pipefail
browser() { bash scripts/browser-e2e.sh --retries=0 --reporter=list "$@"; }
case $PART in
unit) bun run test:ui ;;
choice) browser --repeat-each=3 ui/e2e/account-choice.spec.ts ;;
plan) browser ui/e2e/account-plan.spec.ts ;;
retry) browser ui/e2e/account-plan-retry.spec.ts ;;
import) browser ui/e2e/import-plan.spec.ts ;;
others) browser ui/e2e/role-tab.spec.ts ui/e2e/known-at-once.spec.ts ui/e2e/who-chose.spec.ts ui/e2e/s11-settings.spec.ts ;;
usage-*) browser --fully-parallel --shard="${PART#usage-}/3" ui/e2e/usage.spec.ts ;;
frames)
  cat scripts/ci/probe-frames.txt >> ui/e2e/account-choice.spec.ts
  # The frames alone need limits that the core has counted.
  sed -i 's/^  oldLimit?: number;/  oldLimit?: number;\n  limits?: import("../src\/ipc\/wire.generated").Common_AccountPlanLimits[];/; s/^      limits: \[\],$/      limits: scene.limits ?? [],/' ui/e2e/account-choice.spec.ts
  grep -c "scene.limits" ui/e2e/account-choice.spec.ts
  browser --project=chromium --grep "frames946" ui/e2e/account-choice.spec.ts
  ;;
esac
