#!/usr/bin/env bash
# $1: with (the head) or without (the product of ad330eca under the new cases). Three rounds each.
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
if [[ $1 == without ]]; then git apply .github/probe-968/without_r1.patch || exit 1; fi
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | grep -A12 '^error' | head -80; exit 1; }
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1 | tr -d '\r')
test -x "$BIN" || exit 1
cd crates/ade-core || exit 1
"$BIN" standing::went_on:: interrupt_tests::limit_over:: an_agent_that_goes_on_before_the_announced_reset_is_not_stopped_by_its_own_limit --list 2> /dev/null | tr -d '\r' | sed -n 's/: test$//p' | sort > "$OUT/listed.txt"
echo "CASES $1 listed $(wc -l < "$OUT/listed.txt")"
[[ $(wc -l < "$OUT/listed.txt") == 15 ]] || { cat "$OUT/listed.txt"; exit 1; }
worst=0
for round in 1 2 3; do
  while read -r name; do
    code=0
    "$BIN" --exact "$name" --nocapture > "$OUT/$round-${name##*::}.log" 2>&1 || code=$?
    grep -q "^running 1 test" "$OUT/$round-${name##*::}.log" || code=99
    echo "ROUND $round $code ${name##*::}"
    ((code == 0)) || worst=1
    ((code == 0)) || grep -E "panicked at" -A4 "$OUT/$round-${name##*::}.log" | cut -c1-220
  done < "$OUT/listed.txt"
done
exit $worst
