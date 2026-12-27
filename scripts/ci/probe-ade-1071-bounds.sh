#!/usr/bin/env bash
set -euo pipefail

case_name=ipc::control::tests::account_plan::standing::stopped_work::no_account::the_limit_tab_follows_a_successor_without_a_retry_date
mkdir -p ade1071-logs

exercise() {
  local order=$1 count=$2 status=0
  local log="ade1071-logs/$order.log"
  ADE_1071_ORDER="$order" "$ADE_1071_BINARY" "$case_name" --exact --nocapture >"$log" 2>&1 || status=$?
  cat "$log"
  grep -Fx 'running 1 test' "$log"
  grep -F 'ADE1071 replaying update ' "$log"
  grep -F "in $order order" "$log"
  grep -Fx "ADE1071 observed $count stopped-tab updates" "$log"
  if [[ "$#" == 2 ]]; then
    test "$status" = 0
    grep -F 'test result: ok. 1 passed; 0 failed;' "$log"
  else
    test "$status" = 101
    grep -F 'no_account.rs:' "$log"
    grep -F -- "$3" "$log"
  fi
  printf 'Proved ADE-1071 %s with %s stopped-tab updates\n' "$order" "$count"
}

case "${1:?Name the event order or control}" in
  orders)
    exercise update-first 2
    exercise read-first 2
    grep -F 'ADE1071 released update ' ade1071-logs/read-first.log
    ;;
  duplicate)
    exercise duplicate 2 'assertion failed: updates.windows(2).all(|pair| pair[0] != pair[1])'
    ;;
  no-successor)
    exercise no-successor 2 'each stopped-tab update names the successor:'
    ;;
  third-update)
    exercise third-update 3 'expected at most two stopped-tab updates:'
    ;;
  drop-final)
    exercise drop-final 1 'stopped tab did not show its successor without a retry date before BOUND:'
    ;;
  late-third)
    exercise late-third 3 'expected at most two stopped-tab updates:'
    grep -F 'ADE1071 armed third update after the final event' ade1071-logs/late-third.log
    grep -F 'ADE1071 released late third update' ade1071-logs/late-third.log
    ;;
esac
