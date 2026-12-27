#!/usr/bin/env bash
set -euo pipefail

stop_on_duplicate_successor() {
  local log=$1
  if grep -Fq 'switching on moves sends the stopped tab with its known successor' "$log" &&
    grep -Fq 'Bool(true), Bool(true)' "$log"; then
    printf 'ADE-1071 second true with a real successor. See %s.\n' "$log"
    exit 1
  fi
}

repeat_case() {
  local name=$1 passed=0 failed=0 status log round
  for round in $(seq 1 20); do
    log="ade1071-logs/$name-$round.log"
    status=0
    "$ADE_1071_BINARY" "$CASE_GROUP::$name" --exact --nocapture > "$log" 2>&1 || status=$?
    printf 'ADE-1071 %s %s round %s: exit %s\n' "$RUNNER_OS" "$name" "$round" "$status"
    cat "$log"
    if [[ "$status" == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
      passed=$((passed + 1))
    else
      failed=$((failed + 1))
      stop_on_duplicate_successor "$log"
    fi
  done
  printf 'ADE-1071 %s %s totals: %d passed, %d failed\n' "$RUNNER_OS" "$name" "$passed" "$failed"
  [[ "$passed" == 20 && "$failed" == 0 ]]
}

status=0
repeat_case the_limit_tab_follows_a_successor_without_a_retry_date || status=1
repeat_case the_limit_tab_answers_once_when_the_move_finds_no_account || status=1

group_rounds=1
if [[ "$RUNNER_OS" == Windows ]]; then
  group_rounds=6
fi
for round in $(seq 1 "$group_rounds"); do
  log="ade1071-logs/no-account-$round.log"
  group_status=0
  "$ADE_1071_BINARY" "$CASE_GROUP::" --nocapture > "$log" 2>&1 || group_status=$?
  printf 'ADE-1071 %s no_account round %s: exit %s\n' "$RUNNER_OS" "$round" "$group_status"
  cat "$log"
  stop_on_duplicate_successor "$log"
  grep -E 'test result: ok\. [1-9][0-9]* passed; 0 failed;' "$log" || group_status=1
  [[ "$group_status" == 0 ]] || status=1
done
exit "$status"
