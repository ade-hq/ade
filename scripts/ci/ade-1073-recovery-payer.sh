#!/usr/bin/env bash
set -euo pipefail

root=ipc::control::tests::account_plan
standing="$root::standing"
scoped="$standing::goes_on::scoped_payer"
ten="$scoped::ten_waiting_recoveries_share_one_question"
late="$scoped::a_recovery_that_arrives_after_the_question_asks_for_itself"
alone="$scoped::a_payer_answer_serves_one_recovery_when_the_keychain_cannot_be_read"
log=$(mktemp)
trap 'rm -f "$log"' EXIT

case_run() {
  echo "Case: $1"
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$1" \
    -- --exact --nocapture 2>&1 | tee "$log"
}

passed() {
  case_run "$1"
  grep -Fq 'test result: ok. 1 passed; 0 failed' "$log"
}

control() {
  echo "Control: $2 ($1)"
  if (export "$1=1"; case_run "$2"); then
    echo "The control unexpectedly passed: $2" >&2
    exit 1
  else
    local result=$?
    test "$result" -eq 101
  fi
}

passed accounts::sign_in_mark::tests::a_sign_in_in_any_of_its_places_changes_the_mark
passed accounts::sign_in_mark::tests::the_mark_holds_no_value
passed "$root::paid_sign_in::unpressed::asked_again::a_sign_in_after_the_answer_stops_the_start_that_it_was_given_for"
passed "$standing::standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it"

if [[ "$1" == Windows ]]; then
  exit
fi
passed "$standing::goes_on::signed_in_since::an_answer_serves_the_next_agent_only_while_the_same_sign_in_is_there"
passed "$standing::restart::asked_before_the_line::an_answer_of_this_minute_serves_the_line_while_the_same_sign_in_is_there"
passed "$standing::restart::asked_before_the_line::a_sign_in_after_the_answer_holds_the_line_until_the_plan_is_named_again"
passed "$standing::restart::asked_before_the_line::a_sign_in_that_changes_again_is_asked_about_a_minute_later"
passed "$standing::goes_on::agents_go_on_after_a_restart_by_numbers_without_a_time"
if [[ "$1" != macOS ]]; then
  exit
fi

passed "$ten"
passed "$late"
passed "$alone"

control ADE_1073_ONE_START "$ten"
grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$log"
grep -Fq 'the ten waiting starts share their question' "$log"
control ADE_1073_ALLOW_LATE "$late"
grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$log"
grep -Fq 'the late start needs its own question' "$log"
control ADE_1073_REUSE_ANSWER "$alone"
grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$log"
grep -Fq 'one question for start 2' "$log"
