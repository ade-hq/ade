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
    { grep -aE '^ADE996|^test |panicked at|^assertion|^Codex must|^the late answer|^the 100 percent|^one press|^a failed question|^nobody asks|^a later stop|^dated|^ +(left|right):|^waiting for|^called ' "$log" || true; } | cut -c1-2600
  done
  echo "RESULT $short: fell $fell of $times"
}
late=late_press failed=failed_read
for name in \
  $late::a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume \
  $late::a_late_answer_without_numbers_does_not_open_a_used_up_codex_account_to_a_resume \
  $failed::a_question_without_a_network_does_not_open_a_used_up_codex_account_to_a_resume \
  $failed::a_silent_codex_does_not_open_a_used_up_account_to_a_resume \
  $failed::a_failed_question_does_not_open_an_account_used_up_ten_minutes_ago_to_a_resume \
  $late::room_after_the_used_up_window_of_the_same_instant_does_not_open_codex \
  $late::no_numbers_after_the_used_up_window_of_the_same_instant_do_not_open_codex \
  $late::room_before_the_used_up_window_of_the_same_instant_does_not_open_codex \
  $late::no_numbers_before_the_used_up_window_of_the_same_instant_do_not_open_codex \
  $failed::a_good_answer_after_a_failed_question_opens_the_account_to_a_resume \
  $failed::a_good_codex_answer_after_a_failed_question_replaces_the_used_up_window \
  $failed::a_failed_codex_question_takes_away_a_reading_that_holds_nothing \
  $failed::a_failed_codex_question_holds_the_next_one_back_for_a_minute \
  codex_keeps_its_unread_task_at_its_own_limit_on_resume; do
  rounds "$name" 10
done
module=accounts::limits::tests
rounds an_answer_whose_question_overlaps_leaves_a_used_up_window_that_still_holds 10
exit "$missing"
