#!/usr/bin/env bash
set -euo pipefail

prefix=ipc::control::tests::account_plan
tests=(
  codex_rights::a_repeat_while_the_client_is_silent_gets_the_first_launch_receipt
  codex_rights::a_repeat_while_codex_reads_its_rights_gets_the_first_relaunch_receipt
)
if [[ "$PROBE_MODE" == candidate ]]; then
  tests+=(
    open_wait::a_tab_delayed_by_a_version_question_takes_the_next_free_position
    standing::restart::a_standing_codex_recovery_tries_soon_after_two_config_writes
  )
fi
failures=0
for test in "${tests[@]}"; do
  timed=false
  case "$test" in
    *::a_repeat_while_the_client_is_silent_gets_the_first_launch_receipt | \
      *::a_tab_delayed_by_a_version_question_takes_the_next_free_position) timed=true ;;
  esac
  rounds=1
  if [[ "$PROBE_MODE" == candidate && "$timed" == true ]]; then rounds=20; fi
  for ((round=1; round<=rounds; round++)); do
    log="ade-1069-${test##*::}-$round.log"
    echo "Exact case $prefix::$test ($PROBE_MODE), round $round of $rounds"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
      "$prefix::$test" -- --exact --nocapture 2>&1 | tee "$log" || status=$?
    if [[ "$timed" == true ]] && ! grep -Eq 'VERSION_PARKED_MS [0-9]+' "$log"; then
      echo "::error::The version wait was not measured for $test, round $round"
      failures=1
      continue
    fi
    if [[ "$PROBE_MODE" == candidate ]]; then
      if [[ "$status" == 0 ]] && grep -F 'test result: ok. 1 passed; 0 failed;' "$log"; then
        continue
      fi
    elif [[ "$PROBE_MODE" == without-receipt-order && "$status" != 0 ]] &&
      grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log" &&
      grep -F 'the repeated request passed the first while Codex was still reading' "$log"; then
      continue
    fi
    echo "::error::The expected result was not found for $test, round $round"
    failures=1
  done
done
exit "$failures"
