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
locks=(
  store::database::tests::a_wait_for_a_held_store_ends_by_the_clock_and_not_by_the_sleeps_it_asked_for
  store::database::tests::a_store_let_go_during_a_wait_is_written_and_the_next_wait_is_a_whole_one
  store::database::tests::a_held_store_refuses_a_write_after_its_wait
  ipc::control::tests::open_wait::a_stop_report_is_kept_when_another_writer_lets_go_at_once
  ipc::control::tests::open_wait::a_stop_report_waits_no_longer_than_the_bound_for_a_held_store
)
letters=ipc::control::tests::account_plan::answer_letters
all=("${locks[@]}"
  $letters::a_tab_that_a_held_store_refused_pauses_and_loses_nothing
  $letters::a_held_store_gathers_no_mail_passes_before_a_press
  $letters::a_press_is_answered_in_time_while_another_program_holds_the_store
  $letters::a_held_store_is_tried_with_one_letter_and_at_the_stop_with_all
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
if [[ $RUNNER_OS == Linux ]]; then
  # The census wraps the connection after the open has installed the handler.
  build sandbox,write-census || exit 1
  export ADE_WRITE_CENSUS="$OUT/census.txt"
  rounds census "${locks[@]}"
  unset ADE_WRITE_CENSUS
  echo "commits counted by the census: $(wc -l < "$OUT/census.txt")"
fi
git apply .github/probe-916/without.patch || exit 1
build sandbox || exit 1
rounds without "${all[@]}"
echo "--- what was red"
grep -hE -A3 "panicked at" "$OUT"/*.log | sort | uniq -c | sort -rn | head -40
exit 0
