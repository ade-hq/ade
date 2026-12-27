#!/usr/bin/env bash
set -euo pipefail

case_name=ipc::control::tests::account_plan::standing::stopped_work::no_account::the_limit_tab_follows_a_successor_without_a_retry_date
log=$(mktemp)
trap 'rm -f "$log"' EXIT

exercise() {
  local order=$1 count=$2 status=0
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
    exercise read-first 1
    grep -F 'ADE1071 released update ' "$log"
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
esac
