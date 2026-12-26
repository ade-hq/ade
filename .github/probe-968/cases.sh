#!/usr/bin/env bash
# $1: with (the head) or without (limit_stop.rs of 74940ae9 under the same cases). Three rounds.
set -uo pipefail
mkdir -p "out/$1"
export OUT="$PWD/out/$1"
if [[ $1 == without ]]; then git apply .github/probe-968/without_r2.patch || exit 1; fi
cargo test --locked -p ade-core --lib --test claude_adapter --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | grep -A12 '^error' | head -80; exit 1; }
bin() { jq -r --arg name "$1" 'select(.executable != null and .target.name == $name) | .executable' "$OUT/build.json" | tail -1; }
LIB=$(bin ade_core) ADAPTER=$(bin claude_adapter)
test -x "$LIB" && test -x "$ADAPTER" || exit 1
cd crates/ade-core || exit 1
names() { "$@" --list 2> /dev/null | sed -n 's/: test$//p' | sort; }
{
  names "$LIB" standing::went_on:: interrupt_tests::limit_over:: an_agent_that_goes_on_before_the_announced_reset_is_not_stopped_by_its_own_limit a_session_with_a_message_on_another_account_or_past_its_limit_stands_at_none | sed "s|^|$LIB |"
  names "$ADAPTER" window_close::deliberate_stop_reopens_same_tabs_without_sending_the_prompt_again | sed "s|^|$ADAPTER |"
} > "$OUT/listed.txt"
echo "CASES $1 listed $(wc -l < "$OUT/listed.txt")"
[[ $(wc -l < "$OUT/listed.txt") == 18 ]] || { cat "$OUT/listed.txt"; exit 1; }
worst=0
for round in 1 2 3; do
  while read -r bin name; do
    code=0 log="$OUT/$round-${name##*::}.log"
    "$bin" --exact "$name" --nocapture > "$log" 2>&1 || code=$?
    grep -q "^running 1 test" "$log" || code=99
    echo "ROUND $1 $round $code ${name##*::}"
    ((code == 0)) || { worst=1; grep -E "panicked at" -A4 "$log" | cut -c1-220; }
  done < "$OUT/listed.txt"
done
exit $worst
