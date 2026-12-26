#!/usr/bin/env bash
# The two press cases of a held store: on Linux without the change, where the first must be red for
# the fault itself, and on each system with it, three rounds.
set -uo pipefail
cases=ipc::control::tests::account_plan::answer_letters
gathers=$cases::a_held_store_gathers_no_mail_passes_before_a_press
timed=$cases::a_press_is_answered_in_time_while_another_program_holds_the_store
wrong=0
mkdir -p out
one() { # state, case, the words of its red, "green" or "any"
  local name=${2##*::} log=out/$1-${2##*::}.log words=$3
  cargo test --locked -p ade-core --lib -- --exact "$2" --nocapture > "$log" 2>&1
  local code=$?
  if ! grep -q '^running 1 test' "$log"; then echo "$1 $name: DID NOT RUN"; tail -60 "$log"; wrong=1; return; fi
  if [[ $words == any ]]; then echo "$1 $name: exit $code, for the record"
  elif [[ $words == green && $code == 0 ]]; then echo "$1 $name: green, as expected"
  elif [[ $words != green && $code != 0 ]] && grep -q "$words" "$log"; then echo "$1 $name: red, as expected"
  else echo "$1 $name: NOT AS EXPECTED ($words, exit $code)"; wrong=1; fi
  grep -E -A3 "PROBE|panicked at|^test result" "$log" | head -24
}
git apply .github/probe-908/print.patch || exit 1
if [[ $RUNNER_OS == Linux ]]; then
  git apply -R .github/probe-908/mend.patch || exit 1
  for round in 1 2 3; do one "without-$round" "$gathers" 'passes stood before the store'; done
  for round in 1 2 3; do one "without-$round" "$timed" any; done
  git apply .github/probe-908/mend.patch || exit 1
fi
for round in 1 2 3; do for case in "$gathers" "$timed"; do one "with-$round" "$case" green; done; done
exit $wrong
