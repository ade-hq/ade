#!/usr/bin/env bash
# With the change: the two press cases alone, then in rounds beside the old held-store cases.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
cargo test --locked -p ade-core --lib --no-run --message-format=json > "$OUT/build.json" || exit 1
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
test -x "$BIN" || exit 1
cd crates/ade-core
cases=ipc::control::tests::account_plan::answer_letters
round() { for case in a_held_store_gathers_no_mail_passes_before_a_press a_press_is_answered_in_time_while_another_program_holds_the_store; do
  "$BIN" --exact "$cases::$case" > "$OUT/$1-$case.log" 2>&1; echo "$? $1 $case" >> "$OUT/rounds.txt"
done; }
for n in 1 2 3; do round "alone-$n"; done
touch "$OUT/go"
( while [ -f "$OUT/go" ]; do "$BIN" account_plan::answer_letters:: control::tests::open_wait:: account_plan::open_wait:: mail::raised:: stop_reasons::raised:: supervisor:: account_plan::standing:: >> "$OUT/load.log" 2>&1; done ) &
load=$!
end=$((SECONDS + 900)); n=0
while [ $SECONDS -lt $end ]; do n=$((n + 1)); round "beside-$n"; done
rm -f "$OUT/go"; wait "$load"
echo "rounds"; awk '{print $1, ($2 ~ /^alone/ ? "alone" : "beside"), $3}' "$OUT/rounds.txt" | sort | uniq -c
grep -h "PROBE" "$OUT"/alone-*.log; echo "--- beside, presses"; grep -h "^PROBE [a-z]* press" "$OUT"/beside-*.log | sort -k4 -n -r
echo "--- beside, by holder"; grep -h "^PROBE-WAIT" "$OUT"/beside-*.log | sed "s/.*asked: //" | sort | uniq -c | sort -rn | head -30; echo "--- in the load itself"; grep -h "PROBE" "$OUT/load.log"; grep -E "^test result|FAILED$" "$OUT/load.log" | sort | uniq -c
grep -hE -A2 "panicked at" "$OUT"/alone-*.log "$OUT"/beside-*.log | head -40
! grep -qv '^0 ' "$OUT/rounds.txt"
