#!/usr/bin/env bash
# One case, twelve rounds, four at a time: "with" the mends all must be green, "without" all red.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
build() {
  cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || return 1
  BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
  rm "$OUT/build.json"
  test -x "$BIN"
}
t=ipc::control::tests
p=$t::account_plan
all=($t::held_press::a_second_yes_or_no_stays_behind_the_stop_that_was_pressed_before_it)
one() {
  local log="$OUT/$1-$2-${3##*::}.log" code
  (cd crates/ade-core && "$BIN" --exact "$3") > "$log" 2>&1
  code=$?
  # An empty selection must not pass for a green case.
  grep -q "running 1 test" "$log" || code=none
  # A case that returns at once did nothing: the dialogue has no package on Windows (ADE-903).
  echo "$1 $code ${3##*::} $(grep -o 'finished in .*' "$log")" >> "$OUT/rounds.txt"
}
[[ $1 == with ]] || git apply .github/probe-918/without.patch || exit 1
build || exit 1
for n in $(seq 1 12); do
  one "$1" "$n" "${all[0]}" &
  ((n % 4)) || wait
done
sort "$OUT/rounds.txt"
grep -hE -A3 "panicked at" "$OUT/$1"-*.log | cut -c1-300 | sort | uniq -c | sort -rn | head -40
wanted=0
[[ $1 == with ]] || wanted=101
[[ $(grep -c "^$1 $wanted " "$OUT/rounds.txt") == 12 ]]
