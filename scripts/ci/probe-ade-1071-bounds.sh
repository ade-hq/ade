#!/usr/bin/env bash
set -euo pipefail

group=ipc::control::tests::account_plan::standing::stopped_work::no_account
case_name=$group::the_limit_tab_follows_a_successor_without_a_retry_date
mkdir -p ade1071-logs

exercise() {
  local name=$1 status=0 log="ade1071-logs/$1.log"
  shift
  "$ADE_1071_BINARY" "$@" --nocapture >"$log" 2>&1 || status=$?
  cat "$log"
  return "$status"
}

case "${1:?Name the ADE-1071 probe step}" in
  exact)
    exercise older-client "$case_name" --exact
    grep -F 'test result: ok. 1 passed; 0 failed;' ade1071-logs/older-client.log
    ;;
  orders)
    failures=0
    for order in read-first update-first; do
      passed=0
      for round in $(seq 1 20); do
        name="$order-$round"
        if ADE_1071_ORDER="$order" exercise "$name" "$case_name" --exact &&
          grep -Fq 'test result: ok. 1 passed; 0 failed;' "ade1071-logs/$name.log" &&
          grep -Fq "ADE1071 followed the plan before the final drain ($order)" "ade1071-logs/$name.log"; then
          if [[ "$order" == read-first ]] &&
            ! grep -Fq 'ADE1071 drained the subscription before re-enabling moves' "ade1071-logs/$name.log"; then
            continue
          fi
          passed=$((passed + 1))
        fi
      done
      printf 'ADE1071 %s: %d of 20 passed\n' "$order" "$passed"
      if [[ "$passed" != 20 ]]; then
        failures=$((failures + 1))
      fi
    done
    test "$failures" = 0
    ;;
  group)
    exercise no-account-group "$group::"
    grep -Eq '^test result: ok\. [1-9][0-9]* passed; 0 failed;' ade1071-logs/no-account-group.log
    ;;
  duplicate)
    status=0
    ADE_1071_DUPLICATE=1 ADE_1071_ORDER=update-first exercise duplicate "$case_name" --exact || status=$?
    test "$status" = 101
    grep -F 'ADE1071 duplicate stopped-tab event ' ade1071-logs/duplicate.log
    grep -F 'switching on moves sends the stopped tab with its known successor' ade1071-logs/duplicate.log
    grep -F 'left: [Bool(true), Bool(true)]' ade1071-logs/duplicate.log
    grep -F 'right: [Bool(true)]' ade1071-logs/duplicate.log
    ;;
  *) exit 2 ;;
esac
