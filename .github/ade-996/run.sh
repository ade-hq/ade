#!/usr/bin/env bash
# Runs each case by name and prints its whole output. A fall is recorded here, not judged; the job
# fails only when a case did not run.
set -uo pipefail
mkdir -p logs
module=ipc::control::tests::account_plan::dispatch_wake
missing=0
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > logs/build.log 2>&1 || {
  grep -aA14 '^error' logs/build.log | sed -n 1,160p
  exit 1
}
if [ "${1:-}" = suites ]; then
  cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
    -- accounts:: store:: usage:: agents:: account_plan:: > logs/suites.log 2>&1
  code=$?
  grep -aE 'panicked at|^test .*FAILED|^test result|^failures:|^    [a-z_:]+$' logs/suites.log || true
  exit "$code"
fi
rounds() {
  local name=$1 times=$2 short=${1##*::} fell=0 round log
  for round in $(seq "$times"); do
    log="logs/$short-$round.log"
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
      -- "$module::$name" --exact --show-output > "$log" 2>&1 || fell=$((fell + 1))
    grep -aqE '^test result: .* [01] passed; [01] failed; .* filtered out' "$log" && grep -aq '^running 1 test' "$log" || {
      echo "NOT RUN: $name"; missing=1; tail -n 40 "$log"
    }
    echo "##### $short, round $round of $times"
    { grep -aE '^ADE996|^test |panicked at|^assertion|^Codex must|^the late answer|^the 100 percent|^one press|^a failed question|^nobody asks|^a later stop|^dated|^started without|^the question gives|^nobody named|^the press asks|^the stale|^a known|^ +(left|right):|^waiting for|^called ' "$log" || true; } | cut -c1-2600
  done
  echo "RESULT $short: fell $fell of $times"
}
if [ "${1:-}" = plain ]; then
  rounds codex_keeps_its_unread_task_at_its_own_limit_on_resume 25
  exit "$missing"
fi
late=late_press failed=failed_read
for name in \
  $failed::an_account_used_up_without_a_reset_is_asked_about_at_any_age \
  $failed::a_good_answer_at_the_press_opens_an_account_used_up_without_a_reset \
  $failed::a_failed_question_does_not_open_an_account_used_up_ten_minutes_ago_to_a_resume \
  $late::a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume; do
  rounds "$name" 10
done
module=ipc::control::tests::account_plan::choice
for name in \
  an_old_undated_qwen_limit_uses_the_persons_charge_terms \
  an_old_undated_unaskable_claude_limit_uses_the_persons_charge_terms; do
  rounds "$name" 10
done
exit "$missing"
