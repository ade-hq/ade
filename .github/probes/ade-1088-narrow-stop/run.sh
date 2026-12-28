#!/usr/bin/env bash
set -euo pipefail

out=artifacts/ade-1088-narrow-stop
mkdir -p "$out"
prefix=ipc::control::tests::account_plan::standing::goes_on::lost_prompt
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > "$out/build.log" 2>&1 || {
  tail -n 80 "$out/build.log"
  exit 1
}

unexpected=0
case_log() {
  local name=$1 expected_error=${2:-} code=0
  local log="$out/${ADE_1088_IDLE_ARM:+$ADE_1088_IDLE_ARM-}$name.log"
  if cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
    "$prefix::$name" -- --exact --nocapture > "$log" 2>&1; then
    code=0
  else
    code=$?
  fi
  printf '\n%s\n' "$name"
  cat "$log"
  if [[ $ARM == with-product || -z $expected_error ]]; then
    if (( code != 0 )) || ! grep -qE '^test result: ok\. 1 passed; 0 failed;' "$log"; then
      unexpected=1
    fi
  elif (( code != 101 )) || ! grep -qE '^test result: FAILED\. 0 passed; 1 failed;' "$log" \
    || ! grep -nF "$expected_error" "$log"; then
    unexpected=1
  fi
}

case "$ARM" in
  with-product)
    case_log a_missing_stop_id_keeps_the_idle_agents_wait_notice_and_quota_schedule
    case_log an_oversized_stop_keeps_the_idle_agents_wait_notice_and_quota_schedule
    case_log a_pm_with_a_missing_stop_id_gets_an_immediate_undated_row_and_one_notice
    case_log only_room_asked_after_a_stop_with_a_missing_id_releases_its_letter
    case_log a_crash_after_a_missing_stop_id_recovers_once_fresh_room_is_read
    case_log the_old_prompts_late_stop_leaves_the_new_turn_running
    case_log matching_stop_ids_dated_limits_and_key_accounts_keep_their_existing_paths
    case_log a_stop_for_the_running_turn_is_recorded_after_another_prompt_is_submitted
    ;;
  broad-stop-filter)
    case_log a_stop_for_the_running_turn_is_recorded_after_another_prompt_is_submitted \
      'waiting for the Stop naming the first prompt after the limit ends its turn'
    ;;
  old-product-idle)
    for neighbour in matched dated key; do
      export ADE_1088_IDLE_ARM="$neighbour"
      case_log matching_stop_ids_dated_limits_and_key_accounts_keep_their_existing_paths
    done
    ;;
  *) exit 2 ;;
esac
exit "$unexpected"
