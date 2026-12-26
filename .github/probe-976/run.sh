#!/usr/bin/env bash
# $1: with (the head), held (the mend, but the lock is held over the wait again), open (the mend, but an answer of the
# person still goes to the server), beside (the groups around it, by name).
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
case $1 in held | open) git apply ".github/probe-976/$1.patch" || exit 1 ;; esac
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | grep -A12 '^error' | head -80; exit 1; }
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1 | tr -d '\r')
test -x "$BIN" || exit 1
cd crates/ade-core || exit 1
if [[ $1 == beside ]]; then
  groups=(agents::opencode account_plan::open_code account_plan::private_server account_plan::mail_wake tests::agent_answer tests::waits tests::stop_reasons pty::)
  "$BIN" "${groups[@]}" --list 2> /dev/null | tr -d '\r' | sed -n 's/: test$//p' | sort > "$OUT/listed.txt"
  code=0
  "$BIN" "${groups[@]}" > "$OUT/groups.log" 2>&1 || code=$?
  tr -d '\r' < "$OUT/groups.log" | sed -nE 's/^test (.*) \.\.\. ok$/\1/p' | sort > "$OUT/passed.txt"
  echo "BESIDE exit $code listed $(wc -l < "$OUT/listed.txt") passed by name $(wc -l < "$OUT/passed.txt")"
  echo "NOT READ AS PASSED:"; comm -23 "$OUT/listed.txt" "$OUT/passed.txt" | head -40
  grep -E "^test result|FAILED|panicked at" -A3 "$OUT/groups.log" | cut -c1-260 | head -80
  exit $code
fi
"$BIN" account_plan::last_look:: --list 2> /dev/null | tr -d '\r' | sed -n 's/: test$//p' | sort > "$OUT/listed.txt"
echo "CASES $1 listed $(wc -l < "$OUT/listed.txt")"
[[ $(wc -l < "$OUT/listed.txt") == 3 ]] || { cat "$OUT/listed.txt"; exit 1; }
worst=0
for round in 1 2 3 4 5; do
  while read -r name; do
    code=0 log="$OUT/$round-${name##*::}.log" begun=$SECONDS
    "$BIN" --exact "$name" --nocapture > "$log" 2>&1 || code=$?
    grep -q "^running 1 test" "$log" || code=99
    echo "ROUND $round $code ${name##*::} $((SECONDS - begun)) s"
    ((code == 0)) || { worst=1; grep -E "panicked at" -A4 "$log" | cut -c1-260; }
  done < "$OUT/listed.txt"
done
exit $worst
