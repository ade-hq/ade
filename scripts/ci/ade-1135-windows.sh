#!/usr/bin/env bash
set -euo pipefail

action=${1:?use prepare or case}
arm=${2:?use baseline or candidate}
base=87e3ddbe3e3619ac6d27ed4262cd23a2b731cef3
candidate=fb128af6d6b0338caced976621aecc58d2ef4110

test "$(git rev-parse HEAD^)" = "$candidate"
git merge-base --is-ancestor "$base" "$candidate"
git diff --exit-code "$candidate" HEAD -- crates app contracts docs ui

case "$arm" in
  baseline) arm_head=$base ;;
  candidate) arm_head=$candidate ;;
  *) echo "Unknown arm: $arm" >&2; exit 1 ;;
esac

# Both arms use the same canonical path comparisons and launch assertions.
git restore --source="$arm_head" --worktree -- crates/ade-core/src/accounts
git diff --exit-code "$candidate" -- crates/ade-core/src/ipc
git diff --stat "$candidate" -- crates/ade-core

if [[ $action == prepare ]]; then
  exit 0
fi
[[ $action == case ]]

name=ipc::control::tests::account_plan::shared_codex_home::the_plan_picks_codex_from_the_selected_npm_launchers_catalogue
mkdir -p probe-logs
log="probe-logs/$arm.log"
status=0
cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
  "$name" -- --exact --nocapture 2>&1 | tee "$log" || status=$?
grep -Eq '^running 1 test[[:space:]]*$' "$log"
if [[ $arm == candidate ]]; then
  [[ $status == 0 ]]
  grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored;' "$log"
else
  [[ $status != 0 ]]
  grep -Fq 'test result: FAILED. 0 passed; 1 failed; 0 ignored;' "$log"
  grep -Fq "the plan did not pick the account from the selected Codex launcher's catalogue:" "$log"
  grep -Fq '"model_unsupported"' "$log"
  grep -Fq '"account_model_unavailable"' "$log"
  printf 'Expected catalogue refusal at its assertion: %s\n' "$name"
fi
