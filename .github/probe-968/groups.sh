#!/usr/bin/env bash
# $1: old (the case as it was, with a print of its parts), carries (the core takes the mark alone for
# a limit), case (the case as it is now, with the print), standing or rest (the groups by name).
set -uo pipefail
mkdir -p out
export OUT="$PWD/out"
name=a_session_with_a_message_on_another_account_or_past_its_limit_stands_at_none
full=ipc::control::tests::account_plan::standing::resumed::$name
case $1 in
  old) git apply .github/probe-968/old_case.patch || exit 1 ;;
  carries) git apply .github/probe-968/new_case.patch .github/probe-968/carries.patch || exit 1 ;;
  case) git apply .github/probe-968/new_case.patch || exit 1 ;;
esac
cargo test --locked -p ade-core --lib --features sandbox --no-run --message-format=json > "$OUT/build.json" || { jq -r 'select(.reason == "compiler-message") | .message.rendered' "$OUT/build.json" | grep -A12 '^error' | head -80; exit 1; }
BIN=$(jq -r 'select(.executable != null and .target.name == "ade_core") | .executable' "$OUT/build.json" | tail -1 | tr -d '\r')
test -x "$BIN" || exit 1
cd crates/ade-core || exit 1
case $1 in
  old | carries | case)
    code=0
    "$BIN" --exact "$full" --nocapture > "$OUT/case.log" 2>&1 || code=$?
    echo "CASE $1 exit $code"
    grep -E "^running|^PART|^test result|panicked at" -A3 "$OUT/case.log" | grep -v "^--" | cut -c1-260 | head -40
    grep -q "running 1 test" "$OUT/case.log" || exit 1
    exit $code ;;
  standing) groups=(account_plan::standing) ;;
  rest) groups=(agents:: tasks:: account_plan::window_close account_plan::who_chose store:: --skip account_plan::standing) ;;
esac
"$BIN" "${groups[@]}" --list 2> /dev/null | tr -d '\r' | sed -n 's/: test$//p' | sort > "$OUT/listed.txt"
code=0
"$BIN" "${groups[@]}" > "$OUT/groups.log" 2>&1 || code=$?
# A line of the core can stand between the name and its result, so the names come from the results.
tr -d '\r' < "$OUT/groups.log" | sed -nE 's/^test (.*) \.\.\. ok$/\1/p' | sort > "$OUT/passed.txt"
echo "GROUPS $1 exit $code listed $(wc -l < "$OUT/listed.txt") passed by name $(wc -l < "$OUT/passed.txt")"
echo "NOT READ AS PASSED:"; comm -23 "$OUT/listed.txt" "$OUT/passed.txt" | head -40
grep -E "^test result|FAILED|panicked at" -A2 "$OUT/groups.log" | cut -c1-260 | head -60
exit $code
