#!/usr/bin/env bash
set -euo pipefail

case_name=$CASE_GROUP::the_limit_tab_follows_a_successor_without_a_retry_date
passed=0
matched_baseline_failure=0
unexpected=0
for round in $(seq 1 20); do
  log="ade1071-logs/round-$round.log"
  status=0
  "$ADE_1071_BINARY" "$case_name" --exact --nocapture > "$log" 2>&1 || status=$?
  printf 'ADE-1071 %s %s round %s: exit %s\n' "$RUNNER_OS" "$CASE_TREE" "$round" "$status"
  cat "$log"
  if [[ "$status" == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
    passed=$((passed + 1))
  elif [[ "$CASE_TREE" == main && "$status" == 101 ]] &&
    grep -Fq 'switching on moves sends the stopped tab with its known successor' "$log"; then
    matched_baseline_failure=$((matched_baseline_failure + 1))
  else
    unexpected=$((unexpected + 1))
  fi
  if [[ "$CASE_TREE" == proposed && "$status" != 0 ]] &&
    grep -Fq 'switching on moves sends the stopped tab with its known successor' "$log" &&
    grep -Fq 'Bool(true), Bool(true)' "$log"; then
    printf 'ADE-1071 second true in the proposed case. Stopping after round %s.\n' "$round"
    exit 1
  fi
done
printf 'ADE-1071 %s %s totals: %d passed, %d original assertion failures, %d unexpected\n' \
  "$RUNNER_OS" "$CASE_TREE" "$passed" "$matched_baseline_failure" "$unexpected"

if [[ "$CASE_TREE" == proposed ]]; then
  group_status=0
  "$ADE_1071_BINARY" "$CASE_GROUP::" --nocapture > ade1071-logs/no-account.log 2>&1 || group_status=$?
  cat ade1071-logs/no-account.log
  grep -E 'test result: ok\. [1-9][0-9]* passed; 0 failed;' ade1071-logs/no-account.log || group_status=1
  [[ "$passed" == 20 && "$unexpected" == 0 && "$group_status" == 0 ]]
else
  [[ "$unexpected" == 0 && $((passed + matched_baseline_failure)) == 20 ]]
fi
