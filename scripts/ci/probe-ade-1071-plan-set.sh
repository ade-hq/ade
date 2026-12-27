#!/usr/bin/env bash
set -euo pipefail

case_name=$CASE_GROUP::the_limit_tab_follows_a_successor_without_a_retry_date
passed=0
failed=0
for round in $(seq 1 20); do
  log="ade1071-logs/round-$round.log"
  status=0
  "$ADE_1071_BINARY" "$case_name" --exact --nocapture > "$log" 2>&1 || status=$?
  printf 'ADE-1071 %s round %s: exit %s\n' "$RUNNER_OS" "$round" "$status"
  cat "$log"
  if [[ "$status" == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
    passed=$((passed + 1))
  else
    failed=$((failed + 1))
    if grep -Fq 'switching on moves sends the stopped tab with its known successor' "$log" &&
      grep -Fq 'Bool(true), Bool(true)' "$log"; then
      printf 'ADE-1071 second true with a real successor. Stopping after round %s.\n' "$round"
      exit 1
    fi
  fi
done
printf 'ADE-1071 %s totals: %d passed, %d failed\n' "$RUNNER_OS" "$passed" "$failed"

group_status=0
"$ADE_1071_BINARY" "$CASE_GROUP::" --nocapture > ade1071-logs/no-account.log 2>&1 || group_status=$?
cat ade1071-logs/no-account.log
grep -E 'test result: ok\. [1-9][0-9]* passed; 0 failed;' ade1071-logs/no-account.log || group_status=1
[[ "$passed" == 20 && "$failed" == 0 && "$group_status" == 0 ]]
