#!/usr/bin/env bash
# The three scenes, three rounds each, on the commit that is checked out. $1: where the case lies.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
at=crates/ade-core/src/ipc/control/tests/account_plan
cp "$1/went_on.rs" $at/standing/went_on.rs
sed -i 's/^mod stopped_work;$/mod stopped_work;\nmod went_on;/' $at/standing.rs
git status --short | grep -v '^?? out/'
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | head -80; exit 1; }
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
rm "$OUT/build.json"
test -x "$BIN" || exit 1
one() {
  local log="$OUT/$1-$2.log" code=0
  (cd crates/ade-core && "$BIN" --nocapture --exact "ipc::control::tests::account_plan::standing::went_on::$2") > "$log" 2>&1 || code=$?
  # An empty selection must not pass for a green case.
  grep -q "running 1 test" "$log" || code=none
  echo "ROUND $1 exit $code $2" >> "$OUT/rounds.txt"
}
for n in 1 2 3; do
  for case in a_an_agent_at_work_after_its_limit_comes_back b_an_agent_whose_turn_after_its_limit_is_over_comes_back c_an_agent_that_stands_at_its_limit_stays_down; do
    one "$n" "$case" &
  done
  wait
done
sort -k5 "$OUT/rounds.txt"
for log in "$OUT"/*.log; do
  echo "=== ${log##*/}"
  grep -E "SEEN|FROM recovery_episodes|panicked|left:|right:|whether" "$log"
done
[[ $(wc -l < "$OUT/rounds.txt") == 9 ]] && ! grep -q "exit none" "$OUT/rounds.txt"
