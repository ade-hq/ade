#!/usr/bin/env bash
# All cases of undated_stop, by the arm's own expectation: without the mend the one new case falls
# at its words where the account can be asked (not on Windows), and nothing else falls.
set -uo pipefail
arm=$1 os=$2
mkdir -p logs
module=ipc::control::tests::account_plan::standing::undated_stop::
new=a_worker_resumed_beside_a_waiting_one_is_told_that_adehq_keeps_checking
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > logs/build.log 2>&1 || {
  grep -aA14 '^error' logs/build.log | sed -n 1,160p
  exit 1
}
bad=0
for round in 1 2 3; do
  log=logs/undated_stop-$round.log
  cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
    -- "$module" --show-output > "$log" 2>&1 || true
  echo "##### $arm, $os, round $round"
  { grep -aE '^test |panicked at|^assertion|^ +(left|right):|^waiting for|^Claude Code quota|^one new|^the ' "$log" || true; } | cut -c1-1500
  if [ "$arm" = without-the-mend ] && [ "$os" = Linux ]; then
    grep -aqE '^test result: FAILED. 4 passed; 1 failed' "$log" || { echo "NOT ONE FALL"; bad=1; }
    grep -aqE "^test .*::$new \.\.\. FAILED" "$log" || { echo "ANOTHER CASE FELL"; bad=1; }
    grep -aqF 'en: adehq keeps checking this account and must say so' "$log" || { echo "NOT AT ITS WORDS"; bad=1; }
  else
    grep -aqE '^test result: ok. 5 passed' "$log" || { echo "NOT GREEN"; bad=1; }
  fi
done
exit "$bad"
