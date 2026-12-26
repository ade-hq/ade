#!/usr/bin/env bash
# Probe for the accounts page of ADE-946, on its own branch only.
set -uo pipefail
browser() { bash scripts/browser-e2e.sh --retries=0 --reporter=list "$@"; }
case $PART in
rust)
  bad=0
  cargo test --locked -p ade-core --features test-loopback,sandbox --no-run || exit 1
  echo "TESTS OF ade-core COMPILE"
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- account_plan::all_accounts account_plan::draft store:: || bad=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings && echo "CLIPPY of ade-core is clean" || bad=1
  exit "$bad"
  ;;
unit) bun run test:ui ;;
choice) browser --repeat-each=3 ui/e2e/account-choice.spec.ts ;;
plan) browser ui/e2e/account-plan.spec.ts ;;
retry) browser ui/e2e/account-plan-retry.spec.ts ;;
import) browser ui/e2e/import-plan.spec.ts ;;
others) browser ui/e2e/role-tab.spec.ts ui/e2e/known-at-once.spec.ts ui/e2e/who-chose.spec.ts ui/e2e/s11-settings.spec.ts ;;
usage-*) browser --fully-parallel --shard="${PART#usage-}/3" ui/e2e/usage.spec.ts ;;
edited) browser --repeat-each=6 --grep "An edited share keeps" ui/e2e/account-plan.spec.ts ;;
frames) browser --workers=2 --grep "frames946" ui/e2e/account-choice-frames.spec.ts ;;
red)
  # Everything of this commit but the second reading of the plan: red at the line after the reset.
  git checkout -q 3c287d60607c411163907a8f4ab38adb069a89c2 -- ui/src/accounts/AccountPlanEditor.tsx && bun run build || exit 1
  browser --repeat-each=3 --grep "after a reset that no event tells of" ui/e2e/account-choice.spec.ts > red.log 2>&1
  cat red.log
  if grep -qE "^ +3 failed" red.log; then echo "HALF red: $(grep -oE "account-choice.spec.ts:[0-9]+:[0-9]+$" red.log | sort | uniq -c | tr '\n' ' ')"; else echo "HALF NOT RED"; exit 1; fi
  ;;
row) browser --repeat-each=4 --workers=2 --grep "row946" ui/e2e/account-plan-row.spec.ts ;;
esac
