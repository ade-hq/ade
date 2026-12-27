#!/usr/bin/env bash
set -euo pipefail

: "${ADE_1023_ENGINE:?engine}"
: "${ADE_1023_PRODUCT:?product}"
base=$(git rev-parse "$ADE_1023_PRODUCT~2")
test "$base" = eb15a54ad406779d5070bc2926918d72da9d3e1a

run_page() {
  bunx playwright test --config playwright.ade-1023.config.ts \
    --project "$ADE_1023_ENGINE" --reporter=line "$@"
}

tab='an Antigravity agent waiting for subscription proof says it will retry'
accounts='an unconfirmed Antigravity subscription explains what to do in Accounts'
copy='a stopped tab names the charge check only when the plan says it alone is due'
row='the choice tells of a program that never shows who pays, and of a sign-in with a key'

failed=0
mkdir -p artifacts/ade-1023-frames
run_page --grep "$tab|$accounts|$copy|$row|ADE-1023 frame " || failed=1
frames=$(find artifacts/ade-1023-frames -name '*.png' | wc -l)
echo "$ADE_1023_ENGINE has $frames of 30 expected frames"
test "$frames" -eq 30 || failed=1

# Only the two display changes are restored. The test's wire packets and all
# assertions are kept, including the version and ready checks.
git restore --source="$base" --worktree -- ui/src/core/comes-back.ts ui/src/accounts/AccountsSettings.tsx
bun run build
check_control() {
  local name=$1 case_name=$2 selector=$3 log
  log="artifacts/ade-1023-control-$name.log"
  if run_page --grep "$case_name" 2>&1 | tee "$log"; then
    echo "Control passed unexpectedly: $case_name"
    return 1
  fi
  grep -F "$case_name" "$log" &&
    grep -F "$selector" "$log" &&
    grep -F 'toBeVisible()' "$log" &&
    grep -E '1 failed$' "$log"
}
check_control tab "$tab" 'data-comes-back-note' || failed=1
check_control account "$accounts" 'Откройте Antigravity и проверьте вход.' || failed=1
exit "$failed"
