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
  # The page before this commit, its words too. The three cases have to be red, each at its own line.
  git checkout -q 2eff2bc5b3d6da42ee16da319429b458cf6de627 -- ui/src && bun run build || exit 1
  bad=0
  for name in "says only why, until it is checked" "reads again by itself shows no error" "shows the new block alone"; do
    browser --grep "$name" ui/e2e/account-choice.spec.ts > red.log 2>&1
    cat red.log
    if grep -qE "^ +1 failed" red.log; then echo "HALF red   $name: $(grep -oE "ui/e2e/account-choice.spec.ts:[0-9]+:[0-9]+$|at .*account-choice.spec.ts:[0-9]+:[0-9]+" red.log | tail -1)"; else echo "HALF NOT RED $name"; bad=1; fi
  done
  exit "$bad"
  ;;
row) browser --repeat-each=4 --workers=2 --grep "row946" ui/e2e/account-plan-row.spec.ts ;;
esac
