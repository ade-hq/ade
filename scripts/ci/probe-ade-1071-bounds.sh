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
  diagnostic)
    failures=0
    for baseline in journal snapshot wire; do
      proved=0
      for order in read-first update-first; do
        status=0
        name="$baseline-$order"
        log="ade1071-logs/$name.log"
        ADE_1071_BASELINE="$baseline" ADE_1071_ORDER="$order" \
          exercise "$name" "$case_name" --exact || status=$?
        printf 'ADE1071 %s: one round, exit %d\n' "$name" "$status"
        if ! grep -Fq 'ADE1071 hub head=' "$log"; then
          continue
        fi
        if [[ "$baseline" == journal ]]; then
          if [[ "$status" == 101 ]] &&
            grep -Fq 'events=[] fresh=Some(Bool(true))' "$log" &&
            grep -Fq 'switching on moves sends the stopped tab with its known successor' "$log"; then
            proved=$((proved + 1))
          fi
          continue
        fi
        if [[ "$status" == 0 ]] &&
          grep -Fq 'events=[Bool(true)] fresh=Some(Bool(true))' "$log" &&
          grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
          proved=$((proved + 1))
        fi
      done
      printf 'ADE1071 %s: %d of 2 matched the expected outcome\n' "$baseline" "$proved"
      if [[ "$proved" != 2 ]]; then
        failures=$((failures + 1))
      fi
    done
    test "$failures" = 0
    ;;
  *) exit 2 ;;
esac
