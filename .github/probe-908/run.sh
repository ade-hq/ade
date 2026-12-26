#!/usr/bin/env bash
# With the change: every step of a person's press, three rounds alone, then in two lanes beside the
# whole folder, as the probe of the folder ran.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
cargo check --locked -p ade-core --lib --profile test || exit 1
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || exit 1
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1)
rm "$OUT/build.json"
test -x "$BIN" || exit 1
cd crates/ade-core
cases=ipc::control::tests::account_plan::answer_letters
old=a_held_store_is_tried_with_one_letter_and_at_the_stop_with_all
timed=a_press_is_answered_in_time_while_another_program_holds_the_store
round() {
  "$BIN" --exact "$cases::$2" --nocapture > "$OUT/$1.log" 2>&1
  echo "$? $1 $2" >> "$OUT/rounds.txt"
}
for n in 1 2 3; do round "alone-old-$n" $old; round "alone-timed-$n" $timed; done
touch "$OUT/go"
( while [ -f "$OUT/go" ]; do "$BIN" ipc::control::tests::account_plan:: --skip a_held_store --skip a_press_is_answered >> "$OUT/load.log" 2>&1; done ) & load=$!
end=$((SECONDS + ${LENGTH:-720}))
lane() { n=0; while [ $SECONDS -lt $end ]; do n=$((n + 1)); round "$1-old-$n" $old; round "$1-old-again-$n" $old; round "$1-timed-$n" $timed; done; }
lane a & a=$!
lane b & b=$!
wait "$a" "$b"
rm -f "$OUT/go"; pkill -P "$load"; wait "$load"
echo "rounds"; awk '{split($2, at, "-"); print $1, (at[1] == "alone" ? "alone" : "beside"), $3}' "$OUT/rounds.txt" | sort | uniq -c
echo "--- alone"; grep -h "PROBE" "$OUT"/alone-*.log
echo "--- beside, the slowest presses"; grep -h "^PROBE .* press" "$OUT"/[ab]-*.log | sed 's/^PROBE //' | awk '{for (i = 1; i < NF; i++) if ($i == "press") print $(i + 1), $0}' | sort -rn | head -30
grep -hE -A2 "panicked at" "$OUT"/alone-*.log "$OUT"/[ab]-*.log | head -40
exit 0
