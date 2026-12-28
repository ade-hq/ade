#!/usr/bin/env bash
set -euo pipefail

standing=ipc::control::tests::account_plan::standing::
group=${standing}stopped_work::no_account::
case_name=${group}the_limit_tab_follows_the_last_successor_leaving_the_plan
test_command=(cargo test --locked -p ade-core --features test-loopback,sandbox --lib)
mkdir -p limit-tab-logs

if [[ ${1:-} == force ]]; then
  git apply scripts/ci/limit-tab-force-pass.patch
  log=limit-tab-logs/forced-pass.log
  if "${test_command[@]}" "$case_name" -- --exact 2>&1 | tee "$log"; then
    echo '::error::A recovery pass before the question did not reproduce the failure.'
    exit 1
  fi
  if ! grep -Fq "thread '$case_name'" "$log" ||
     ! grep -Fq 'the source cannot pay unattended, but the successor can still take the worker' "$log" ||
     ! grep -Eq 'limit_goes_on=.*; second_account=.*; moves_by_itself=.*; recovery_episode=' "$log" ||
     ! grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$log"; then
    echo '::error::The forced pass failed before the original assertion or its diagnostic.'
    exit 1
  fi
  echo 'The forced pass reproduced the original limit-tab assertion.'
  exit 0
fi

failed=0
run_cases() {
  local name=$1 filter=$2 check=$3
  shift 3
  local log="limit-tab-logs/$name.log"
  echo "Running $name"
  if ! "${test_command[@]}" "$filter" -- "$@" 2>&1 | tee "$log" ||
     ! grep -Eq "$check" "$log"; then
    failed=1
    echo "::error::$name failed or ran no cases."
  fi
}

for round in {1..20}; do
  run_cases "single-$round" "$case_name" '^test result: ok\. 1 passed; 0 failed;' --exact
done
for round in {1..5}; do
  run_cases "no-account-$round" "$group" '^test result: ok\. [1-9][0-9]* passed; 0 failed;'
done
if [[ $RUNNER_OS == macOS ]]; then
  run_cases standing "$standing" '^test result: ok\. [1-9][0-9]* passed; 0 failed;'
  if ! grep -Fq "test $case_name" limit-tab-logs/standing.log; then
    echo '::error::The named limit-tab case did not run beside standing.'
    failed=1
  fi
fi
exit "$failed"
