#!/usr/bin/env bash
set -euo pipefail

: "${ADE_1023_ENGINE:?engine}"
: "${ADE_1023_PRODUCT:?product}"
base=eb15a54ad406779d5070bc2926918d72da9d3e1a
unfixed=2c3637849b0134fcd1a98e83cfda2feaff39a0e3

run_page() {
  bun run e2e:browser \
    --project "$ADE_1023_ENGINE" --reporter=line "$@"
}

tab='an Antigravity agent waiting for subscription proof says it will retry'
accounts='an unconfirmed Antigravity subscription explains what to do in Accounts'
copy='a stopped tab names the charge check only when the plan says it alone is due'
row='the choice tells of a program that never shows who pays, and of a sign-in with a key'
silent='checking sign-in reports no answer from Antigravity'
once='an account just signed in to is asked about extra charges, and any other press passes it by'

failed=0
mkdir -p artifacts/ade-1023-frames
run_page --grep "$tab|$accounts|$copy|$row|$silent|$once|ADE-1023 frame " || failed=1
frames=$(find artifacts/ade-1023-frames -name '*.png' | wc -l)
echo "$ADE_1023_ENGINE has $frames of 30 expected frames"
test "$frames" -eq 30 || failed=1

# Only the two display changes are restored. The test's wire packets and all
# assertions are kept, including the version and ready checks.
git fetch --depth=1 origin "$base" "$unfixed"
git restore --source="$base" --worktree -- ui/src/core/comes-back.ts ui/src/accounts/AccountsSettings.tsx
bun run build
check_control() {
  local name=$1 case_name=$2 selector=$3 detail=${4:-} log
  log="artifacts/ade-1023-control-$name.log"
  if run_page --grep "$case_name" 2>&1 | tee "$log"; then
    echo "Control passed unexpectedly: $case_name"
    return 1
  fi
  grep -F "$case_name" "$log" &&
    grep -F "$selector" "$log" &&
    grep -F 'toBeVisible()' "$log" &&
    grep -E '1 failed$' "$log" &&
    { [[ -z "$detail" ]] || grep -F "$detail" "$log"; }
}
check_control tab "$tab" 'data-comes-back-note' || failed=1
check_control account "$accounts" 'Откройте Antigravity и проверьте вход.' || failed=1

git restore --source="$unfixed" --worktree -- ui/src/accounts/AccountsSettings.tsx
bun run build
check_control silent "$silent" 'Antigravity пока не дал нового ответа. Проверьте ещё раз через минуту.' 'element(s) not found' || failed=1
check_control once "$once" 'Не проверено, возможна ли на этом аккаунте доплата после лимита.' 'resolved to 2 elements' || failed=1
exit "$failed"
