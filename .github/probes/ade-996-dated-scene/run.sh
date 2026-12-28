#!/usr/bin/env bash
set -euo pipefail

dated=ipc::control::tests::account_plan::standing::goes_on::a_dated_stop_keeps_its_wait_when_restart_sees_room_asked_before_the_stop
log_dir=artifacts/ade-996-dated-scene
mkdir -p "$log_dir"
failed=0

run_case() {
  local name=$1 suffix=${2:-} log
  log="$log_dir/${name##*::}$suffix.log"
  local status=0
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$name" -- --exact --show-output > "$log" 2>&1 || status=$?
  printf '%s%s exited with %s\n' "$name" "$suffix" "$status"
  grep -aE '^running [0-9]+ tests?$|^test result:|^test .* (ok|FAILED)$|panicked at|^error|quota probing is unavailable' "$log" || true
  if [[ "$status" != 0 ]] || ! grep -aFq "test $name ... ok" "$log" || ! grep -aEq '^test result: ok\. 1 passed; 0 failed;' "$log"; then
    failed=1
  fi
}

run_case ipc::control::tests::account_plan::standing::goes_on::a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date
run_case ipc::control::tests::account_plan::standing::goes_on::a_restart_brings_back_no_agent_that_waited_at_a_bound
run_case agents::codex_binding::tests::only_a_done_turn_ends_well_and_the_next_turn_does_not_hide_it
run_case ipc::control::tests::account_plan::dispatch_wake::a_pm_resume_does_not_promise_automatic_mail_without_a_quota_reader
run_case ipc::control::tests::account_plan::team_dialogue::a_limit_in_dialogue_waits_at_once_and_is_told_once
run_case ipc::control::tests::stop_reasons::raised::a_dispatcher_whose_tab_waits_for_the_person_adds_a_row_and_no_second_notification
run_case ipc::control::tests::waits::a_single_agent_tells_its_answer_and_a_limit_claude_does_not_leave_itself
run_case ipc::control::tests::waits::a_limit_is_told_once_when_a_turn_the_client_began_fails_at_it_again
if [[ "$RUNNER_OS" == Windows ]]; then
  for round in {1..10}; do
    run_case "$dated" "-round-$round"
  done
else
  run_case "$dated"
fi
exit "$failed"
