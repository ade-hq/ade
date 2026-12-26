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
frames) browser --project=chromium --grep "frames946" ui/e2e/account-choice-frames.spec.ts ;;
row) browser --repeat-each=4 --workers=2 --grep "row946" ui/e2e/account-plan-row.spec.ts ;;
esac
