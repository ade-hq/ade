#!/usr/bin/env bash
# The cases of ADE-916, three rounds with the change and three without it, one at a time.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
cargo check --locked -p ade-core --lib --profile test || exit 1
build() {
  cargo test --locked -p ade-core --lib --features "$1" --no-run --message-format=json > "$OUT/build.json" || return 1
  BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
  rm "$OUT/build.json"
  test -x "$BIN"
}
all=(
  supervisor::dispatch_tests::timer::a_timer_rests_after_a_pass_that_met_a_held_database
  supervisor::dispatch_tests::timer::a_timer_gathers_no_passes_and_goes_on_after_one_that_panics
  ipc::control::tests::account_plan::answer_letters::a_tab_that_a_held_store_refused_pauses_and_loses_nothing
  ipc::control::tests::account_plan::answer_letters::a_held_store_gathers_no_mail_passes_before_a_press
  ipc::control::tests::account_plan::answer_letters::a_held_store_is_tried_with_one_letter_and_at_the_stop_with_all
)
rounds() {
  local name=$1 case n log code
  shift
  for n in 1 2 3; do for case in "$@"; do
    log="$OUT/$name-$n-${case##*::}.log"
    (cd crates/ade-core && "$BIN" --exact "$case") > "$log" 2>&1
    code=$?
    # An empty selection must not pass for a green case.
    grep -q "running 1 test" "$log" || code=none
    echo "$name $code ${case##*::} $(grep -ohE '(refused after|store took) [0-9.]+m?s' "$log" | tr '\n' ' ')" | tee -a "$OUT/rounds.txt"
  done; done
}
build sandbox || exit 1
rounds with "${all[@]}"
git apply .github/probe-916/without.patch || exit 1
build sandbox || exit 1
rounds without "${all[@]}"
echo "--- what was red"
grep -hE -A3 "panicked at" "$OUT"/*.log | sort | uniq -c | sort -rn | head -40
exit 0
