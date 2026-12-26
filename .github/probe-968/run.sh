#!/usr/bin/env bash
# The cases of ADE-968, three rounds. $1: with the mend, without it, or unguarded (the mend without
# the memory of the reset that the session told). A red case ends this red.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
case $1 in
  with | beside) ;;
  # No answer ever ends the limit.
  without) git apply .github/probe-968/without.patch || exit 1 ;;
  # Any Stop ends it, as the first version of the mend had it.
  anystop) git apply .github/probe-968/anystop.patch || exit 1 ;;
  unguarded) git apply .github/probe-968/guard.patch || exit 1 ;;
  *) exit 1 ;;
esac
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | grep -A12 '^error' | head -80; exit 1; }
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
rm "$OUT/build.json"
test -x "$BIN" || exit 1
s=ipc::control::tests::account_plan::standing
w=$s::went_on
u=agents::claude::launch::interrupt_tests::limit_over
all=(
  $w::an_agent_at_work_after_its_limit_comes_back
  $w::an_agent_whose_turn_after_its_limit_is_over_comes_back
  $w::an_agent_that_stands_at_its_limit_stays_down
  $w::an_agent_whose_next_prompt_meets_the_limit_again_stays_down
  $u::an_answer_after_the_limit_ends_it_and_a_prompt_alone_does_not
  $u::a_prompt_without_an_answer_leaves_the_limit
  $u::a_tool_that_ends_while_the_session_stands_at_its_limit_is_no_answer
  $u::a_stop_without_a_new_prompt_leaves_the_limit
  $u::a_stop_after_a_limit_told_by_the_stream_leaves_it
  $u::an_answer_too_long_for_the_forwarder_ends_the_limit_too
  $s::stopped_work::own_stops::announced_reset::asked::an_agent_that_goes_on_before_the_announced_reset_is_not_stopped_by_its_own_limit
)
# The old cases beside, in a job of their own.
if [[ $1 == beside ]]; then
  code=0
  (cd crates/ade-core && "$BIN" agents:: tasks:: account_plan::standing account_plan::window_close account_plan::who_chose store::) > "$OUT/beside.log" 2>&1 || code=$?
  grep -E "^test result|FAILED|panicked at" -A2 "$OUT/beside.log" | head -60
  exit $code
fi
one() {
  local log="$OUT/$1-${2##*::}.log" code=0
  (cd crates/ade-core && "$BIN" --exact "$2") > "$log" 2>&1 || code=$?
  # An empty selection must not pass for a green case.
  grep -q "running 1 test" "$log" || code=none
  # A dialogue case that ends at once did nothing: the dialogue has no package on Windows (ADE-903).
  echo "ROUND $code ${2##*::} $(grep -o 'finished in .*' "$log")" >> "$OUT/rounds.txt"
}
for n in 1 2 3; do
  for case in "${all[@]}"; do one "$n" "$case" & done
  wait
done
sort -k3 "$OUT/rounds.txt"
grep -hE -A3 "panicked at" "$OUT"/[123]-*.log | sort | uniq -c | sort -rn | head -40
bad=0
[[ $(grep -c '^ROUND 0 ' "$OUT/rounds.txt") == $((3 * ${#all[@]})) ]] || bad=1
exit $bad
