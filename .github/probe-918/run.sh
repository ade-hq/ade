#!/usr/bin/env bash
# The cases of a press that is tried again, three rounds with the change and three without it.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
cargo check --locked -p ade-core --lib --profile test || exit 1
build() {
  cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || return 1
  BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
  rm "$OUT/build.json"
  test -x "$BIN"
}
t=ipc::control::tests
all=(
  $t::held_press::a_press_beside_a_held_store_takes_place_once_when_it_is_free
  $t::held_press::a_press_beside_a_store_held_throughout_is_told_why_and_works_later
  $t::held_press::typing_goes_ahead_of_a_refused_press_and_a_switch_pressed_on_and_off_ends_off
  $t::held_press::a_press_on_another_agent_waits_for_no_slow_start
  $t::held_press::a_press_that_the_store_refuses_after_its_admission_is_not_tried_again
  $t::held_press::a_yes_or_no_stays_behind_the_refused_stop_of_its_agent
  $t::held_press::a_yes_or_no_waits_for_no_press_on_another_agent
  $t::held_press::a_yes_or_no_waits_for_the_end_of_a_slow_stop_of_its_agent
  $t::held_press::a_yes_or_no_behind_a_stop_that_fails_takes_place_after_it
  $t::held_press::a_yes_or_no_behind_a_stop_that_does_not_end_is_told_so_and_works_later
  $t::held_press::each_switch_beside_a_held_store_is_set_once_it_is_free_and_untouched_after_a_no
  $t::agent_answer::held_press::an_answer_does_not_overtake_the_stop_of_its_agent
)
# The cases wait for one another's clocks nowhere, so the cases of a round run side by side.
one() {
  local log="$OUT/$1-$2-${3##*::}.log" code
  (cd crates/ade-core && "$BIN" --exact "$3") > "$log" 2>&1
  code=$?
  # An empty selection must not pass for a green case.
  grep -q "running 1 test" "$log" || code=none
  echo "$1 $code ${3##*::}" >> "$OUT/rounds.txt"
}
rounds() {
  local name=$1 n case
  shift
  for n in 1 2 3; do
    for case in "$@"; do one "$name" "$n" "$case" & done
    wait
  done
  grep "^$name " "$OUT/rounds.txt" | sort | uniq -c
}
build || exit 1
rounds with "${all[@]}"
cat "$OUT/rounds.txt" > "$OUT/with.txt"
git apply .github/probe-918/one-name.patch && build || exit 1
rounds one-name "$t::held_press::a_yes_or_no_waits_for_no_press_on_another_agent"
git apply -R .github/probe-918/one-name.patch && git apply .github/probe-918/one-second.patch && build || exit 1
rounds one-second "$t::held_press::a_yes_or_no_waits_for_the_end_of_a_slow_stop_of_its_agent"
git apply -R .github/probe-918/one-second.patch && git apply .github/probe-918/no-bound.patch && build || exit 1
rounds no-bound "$t::held_press::a_yes_or_no_behind_a_stop_that_does_not_end_is_told_so_and_works_later"
git apply -R .github/probe-918/no-bound.patch && git apply .github/probe-918/without.patch && build || exit 1
rounds without "${all[@]}"
echo "--- what was red"
grep -hE -A3 "panicked at" "$OUT"/*.log | sort | uniq -c | sort -rn | head -40
# A green run means that nothing was red with the change.
[[ $(grep -c '^with 0 ' "$OUT/rounds.txt") == $((3 * ${#all[@]})) ]]
