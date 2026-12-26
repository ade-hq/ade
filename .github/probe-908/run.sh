#!/usr/bin/env bash
# With the change: the step case and the timer case, three rounds each, then the old held-store cases.
set -uo pipefail
step=tasks::tests::mail::raised::a_held_database_is_tried_with_one_step_and_both_are_taken_once_it_is_free
timer=supervisor::dispatch_tests::timer::a_timer_gathers_no_passes_and_goes_on_after_one_that_panics
wrong=0
mkdir -p out
for round in 1 2 3; do for case in "$step" "$timer"; do
  name=${case##*::} log=out/with-$round-${case##*::}.log
  cargo test --locked -p ade-core --lib -- --exact "$case" > "$log" 2>&1
  code=$?
  if [[ $code == 0 ]] && grep -q '^test result: ok. 1 passed' "$log"; then echo "with-$round $name: green"
  else echo "with-$round $name: NOT GREEN (exit $code)"; wrong=1; tail -40 "$log"; fi
done; done
echo "--- the old cases of a held store, and the new ones among them"
cargo test --locked -p ade-core --lib -- account_plan::answer_letters:: control::tests::open_wait:: account_plan::open_wait:: mail::raised:: stop_reasons::raised:: supervisor:: account_plan::standing:: 2>&1 | tee out/old.log | tail -60
[[ ${PIPESTATUS[0]} == 0 ]] || wrong=1
exit $wrong
