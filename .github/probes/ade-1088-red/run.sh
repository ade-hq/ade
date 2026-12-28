#!/usr/bin/env bash
set -euo pipefail

out=artifacts/ade-1088-red
mkdir -p "$out"
prefix=ipc::control::tests::account_plan::standing::goes_on::lost_prompt
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > "$out/build.log" 2>&1 || {
  tail -n 80 "$out/build.log"
  exit 1
}

unexpected=0
case_log() {
  local name=$1 expected_error=${2:-} code=0 log="$out/$1.log"
  if cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
    "$prefix::$name" -- --exact --nocapture > "$log" 2>&1; then
    code=0
  else
    code=$?
  fi
  printf '\n%s\n' "$name"
  rg -n '^test result: |panicked at |^running [0-9]+ tests?$' "$log" || true
  if [[ -z $expected_error ]]; then
    if (( code != 0 )) || ! rg -q '^test result: ok\. 1 passed; 0 failed;' "$log"; then
      tail -n 80 "$log"
      unexpected=1
    fi
  elif (( code != 101 )) || ! rg -q '^test result: FAILED\. 0 passed; 1 failed;' "$log" \
    || ! rg -nF "$expected_error" "$log"; then
    tail -n 80 "$log"
    unexpected=1
  fi
}

case_log a_missing_stop_id_keeps_the_idle_agents_wait_notice_and_quota_schedule \
  'an idle Claude whose Stop lost its ID needs an undated row'
case_log an_oversized_stop_keeps_the_idle_agents_wait_notice_and_quota_schedule \
  'an idle Claude whose Stop lost its ID needs an undated row'
case_log a_pm_with_a_missing_stop_id_gets_an_immediate_undated_row_and_one_notice \
  'a PM with a missing Stop ID must have the undated row at once'
case_log only_room_asked_after_a_stop_with_a_missing_id_releases_its_letter \
  'a late reply to an old question must keep the letter at the undated hold'
case_log a_crash_after_a_missing_stop_id_recovers_once_fresh_room_is_read \
  'the selected Claude generation started: Timeout'
case_log matching_stop_ids_dated_limits_and_key_accounts_keep_their_existing_paths
exit "$unexpected"
