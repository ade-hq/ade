#!/usr/bin/env bash
set -euo pipefail

case "$ARM" in
  fixed)
    names='ADE-1092 late plan status'
    total=10
    ;;
  plan-before)
    names='ADE-1092 late plan status.* at (390|1200)px$'
    failure='Error: Plan status must not move Start'
    total=8
    ;;
  dialogue-before)
    names='ADE-1092 late plan status \((blocked|next account)\).* at 390px$'
    failure='Error: The plan status stays visible in Dialogue'
    total=2
    ;;
  *) exit 2 ;;
esac

if [[ "$1" == prepare ]]; then
  case "$ARM" in
    plan-before)
      git restore --source=75d8aebd8378be7061067d0d0e6ec5ff62b42399 --worktree -- \
        ui/src/accounts/AccountPlanStatus.tsx ui/src/core/ProjectTerminals.tsx \
        ui/src/core/RoleTabHeader.tsx ui/src/dialogue/dialogue.css
      ;;
    dialogue-before)
      git restore --source=bc913037ff359def482a44e774ae899cf61156c3 --worktree -- \
        ui/src/core/ProjectTerminals.tsx
      ;;
  esac
  exit 0
fi

status=0
bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts --project="$ENGINE" \
  --grep "$names" --workers=2 --retries=0 --reporter=list --trace=retain-on-failure 2>&1 \
  | tee plan.log || status=$?

if [[ "$ARM" == fixed ]]; then
  test "$status" = 0
  grep -Eq "(^|[^0-9])${total} passed" plan.log
else
  test "$status" = 1
  test "$(grep -cF "$failure" plan.log)" = "$total"
  grep -Eq "(^|[^0-9])${total} failed" plan.log
fi
