#!/usr/bin/env bash
# The cases of ADE-918, three rounds with the change, without it, and with a second try that forgets
# the limit of the first.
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
plan=ipc::control::tests::account_plan
all=(
  $plan::standing::refused_look::a_limit_told_beside_a_held_store_is_stored_with_its_reset
  ipc::control::tests::open_wait::a_stop_report_waits_no_longer_than_the_bound_for_a_held_store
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
git apply .github/probe-918/without.patch && build || exit 1
rounds without "${all[@]}"
echo "--- what was red"
grep -hE -A3 "panicked at" "$OUT"/*.log | sort | uniq -c | sort -rn | head -40
exit 0
