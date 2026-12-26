#!/usr/bin/env bash
# The cases of a held store without the change, where each must be red for the fault itself, and with it.
set -uo pipefail
gathers=ipc::control::tests::account_plan::answer_letters::a_held_store_gathers_no_mail_passes_before_a_press
step=tasks::tests::mail::raised::a_held_database_is_tried_with_one_step_and_both_are_taken_once_it_is_free
timer=supervisor::dispatch_tests::timer::a_timer_gathers_no_passes_and_goes_on_after_one_that_panics
wrong=0
mkdir -p out
one() { # state, case, the words of its red or "green"
  local name=${2##*::} log=out/$1-${2##*::}.log words=$3
  cargo test --locked -p ade-core --lib -- --exact "$2" > "$log" 2>&1
  local code=$?
  if ! grep -q '^running 1 test' "$log"; then echo "$1 $name: DID NOT RUN"; tail -60 "$log"; wrong=1; return; fi
  if [[ $words == green && $code == 0 ]]; then echo "$1 $name: green, as expected"
  elif [[ $words != green && $code != 0 ]] && grep -q "$words" "$log"; then echo "$1 $name: red, as expected"
  else echo "$1 $name: NOT AS EXPECTED ($words, exit $code)"; wrong=1; fi
  grep -E -A3 "panicked at|^test result" "$log" | head -20
}
git apply -R .github/probe-908/mend.patch || exit 1
one without "$gathers" 'passes stood before the store'
one without "$step" 'each step waits for the other program'
git apply .github/probe-908/mend.patch || exit 1
for round in 1 2 3; do for case in "$gathers" "$step" "$timer"; do one "with-$round" "$case" green; done; done
echo "--- the old cases of a held store with the change"
cargo test --locked -p ade-core --lib -- account_plan::answer_letters:: control::tests::open_wait:: account_plan::open_wait:: mail::raised:: stop_reasons::raised:: supervisor:: account_plan::standing:: 2>&1 | tee out/old.log | tail -60
[[ ${PIPESTATUS[0]} == 0 ]] || wrong=1
exit $wrong
