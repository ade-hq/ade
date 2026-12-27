#!/usr/bin/env bash
set -euo pipefail

test_filter="announced_reset::vendor_window::"
test_source=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset/vendor_window.rs
before=65b578f2ffdadd0600f4ba253375f2acae8829e3
cutoff_case=a_question_started_before_a_vendor_stop_cannot_release_it
repeat_case=a_neighbours_repeat_cannot_discard_a_question_asked_after_the_stop

vendor_tests() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$test_filter$1" -- --show-output "${@:2}"
}

if [[ "$1" == positive ]]; then
  args=()
  total=17
  if [[ "$RUNNER_OS" == Windows ]]; then
    args=(--skip "$cutoff_case" --skip "$repeat_case")
    total=15
  fi
  result=0
  vendor_tests "" "${args[@]}" > vendor-window.log 2>&1 || result=$?
  cat vendor-window.log
  test "$result" = 0
  grep -F "test result: ok. $total passed;" vendor-window.log
  exit
fi

expect_red() {
  local case_name=$1 message=$2 result=0
  vendor_tests "$case_name" > "$case_name.log" 2>&1 || result=$?
  cat "$case_name.log"
  grep -F 'test result: FAILED. 0 passed; 1 failed;' "$case_name.log" &&
    grep -F "$message" "$case_name.log" &&
    test "$result" != 0
}

# Keep the review's new tests while restoring the preceding product source.
mapfile -t product < <(git diff --name-only "$before" "$ADE_1000_HEAD" -- crates | grep -v '/tests/')
git restore --source="$before" -- "${product[@]}"
trap 'git restore -- "${product[@]}" "$test_source"' EXIT
failed=0
expect_red confirmed_resume_still_obeys_the_plan_and_role_choice 'account_changed' || failed=1
expect_red a_carried_session_is_offered_its_own_account_when_the_plan_has_no_room 'no_account' || failed=1
expect_red a_restored_limit_without_a_plan_cannot_be_confirmed 'restore_limit' || failed=1
expect_red an_unnamed_or_plan_start_cannot_confirm_a_full_account '/args/confirm_full_limit' || failed=1
expect_red a_confirmation_cannot_move_a_session_or_pay_by_key 'billing_unverified' || failed=1
expect_red a_confirmed_agent_ignores_a_neighbouring_sessions_full_line 'the repeat must not advance the full sample' || failed=1
expect_red a_native_vendor_stop_keeps_its_time_after_the_generation_ends "finishing the generation must keep the native vendor stop's cutoff" || failed=1
if [[ "$RUNNER_OS" == Linux ]]; then
  expect_red "$repeat_case" 'must not displace the answer asked after the vendor stop' || failed=1
fi
git restore -- "${product[@]}"

if [[ "$RUNNER_OS" == Linux ]]; then
  question=crates/ade-core/src/accounts/claude_question.rs
  trap 'git restore -- "${product[@]}" "$test_source" "$question"' EXIT
  python3 - "$question" <<'PY'
from pathlib import Path
from sys import argv

path = Path(argv[1])
source = path.read_text()
cutoff = """store
                .claude_vendor_stop_since(id, sample_at)
                .map_err(store_error)?
                .map_or(given.min(asked_at) < sample_at, |stop| {
                    given.min(asked_at) <= stop
                })"""
assert source.count(cutoff) == 1
path.write_text(source.replace(cutoff, "given.min(asked_at) < sample_at"), newline="\n")
PY
  expect_red "$cutoff_case" 'a question sent before the vendor stop must not replace the full reading' || failed=1
  git restore -- "$question"

  # Both original rule mutations and the actual stand-in quota timing use this reviewed tree.
  bash scripts/ci/ade-1000-halves.sh || failed=1
fi
exit "$failed"
