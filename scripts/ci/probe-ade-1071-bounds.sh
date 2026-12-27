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
    for order in read-first update-first; do
      status=0
      ADE_1071_ORDER="$order" exercise "$order" "$case_name" --exact || status=$?
      if ! grep -Fq "ADE1071 diagnostic order=Some(\"$order\")" "ade1071-logs/$order.log"; then
        printf 'ADE1071 %s: the diagnostic was not reached\n' "$order"
        failures=$((failures + 1))
      fi
      printf 'ADE1071 %s: one round, exit %d\n' "$order" "$status"
      if [[ "$status" != 0 ]]; then
        failures=$((failures + 1))
      fi
    done
    test "$failures" = 0
    ;;
  *) exit 2 ;;
esac
