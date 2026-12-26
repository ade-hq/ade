#!/usr/bin/env bash
# The cases of the review's findings, three rounds with the mends and three without them, and the
# cases beside them once.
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
all=(
  ipc::turns::tests::a_word_that_is_late_when_its_stop_ends_does_not_reach_the_agent
  $t::held_press::a_yes_or_no_whose_agent_is_found_only_after_its_time_does_not_reach_it
  $p::standing::refused_look::an_agent_that_met_its_limit_beside_a_held_store_comes_back_after_its_reset
)
one() {
  local log="$OUT/$1-$2-${3##*::}.log" code
  (cd crates/ade-core && "$BIN" --exact "$3") > "$log" 2>&1
  code=$?
  # An empty selection must not pass for a green case.
  grep -q "running 1 test" "$log" || code=none
  # A case that returns at once did nothing: the dialogue has no package on Windows (ADE-903).
  echo "$1 $code ${3##*::} $(grep -o 'finished in .*' "$log")" >> "$OUT/rounds.txt"
}
rounds() {
  local n case
  for n in 1 2 3; do
    for case in "${all[@]}"; do one "$1" "$n" "$case" & done
    wait
  done
  grep "^$1 " "$OUT/rounds.txt" | sort
}
build || exit 1
rounds with
beside=($t::held_press agent_answer::held_press $p::refused_writes $p::answer_letters refused_look ipc::turns store::database)
[[ $RUNNER_OS == Linux ]] && beside+=($p::standing::resumed $p::standing::limit_move $p::standing::stopped_work $p::standing::restart $p::standing::goes_on $p::team_dialogue $p::overloaded $t::open_wait pty::)
code=0
(cd crates/ade-core && "$BIN" "${beside[@]}") > "$OUT/beside.log" 2>&1 || code=$?
echo "VERDICT beside exit $code"
grep -E "^test result|FAILED|panicked at" -A2 "$OUT/beside.log" | head -60
git apply .github/probe-918/without.patch && build || exit 1
rounds without
echo "--- what was red"
grep -hE -A3 "panicked at" "$OUT"/with*.log | sort | uniq -c | sort -rn | head -40
[[ $code == 0 && $(grep -c '^with 0 ' "$OUT/rounds.txt") == $((3 * ${#all[@]})) ]]
