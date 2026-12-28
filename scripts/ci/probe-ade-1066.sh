#!/usr/bin/env bash
# Probe for ADE-1066, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(ok|FAILED)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -160; failed=1; fi
}
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
# half <what> <case=words of its panic>...: exactly these cases of $only fall, each on the words named.
half() {
  local what=$1; shift
  echo "=== HALF $what"; git diff -U0 -- crates | grep -a "^[-+@]"
  [ -n "${DRY:-}" ] && { git checkout -q HEAD -- crates; return; }
  [ -n "${CHECK:-}" ] && { compiles; git checkout -q HEAD -- crates; return; }
  local before=$failed
  run --no-fail-fast --lib -- $only
  if python3 - "$@" <<'PY'
import re, sys
due = dict(one.split("=", 1) for one in sys.argv[1:])
log = open("run.log", encoding="utf8", errors="replace").read()
fell = {m[1].split("::")[-1]: m[2] for m in
        re.finditer(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:$)", log, re.S | re.M)}
good = bool(fell) and set(fell) == set(due)
for case, said in fell.items():
    panic = said[said.find("panicked at"):]
    named = case in due and due[case] in panic
    good &= named
    print("FELL", case, "on the named words" if named else "ON OTHER WORDS:\n" + panic[:900])
    print("  said before:", said[:said.find("thread '")].strip()[-200:])
print("never fell:", sorted(set(due) - set(fell)))
sys.exit(not good)
PY
  then echo "HALF RED: exactly the named cases fell, on the named words"; failed=$before
  else echo "HALF PROVES NOTHING"; failed=1; fi
  git checkout -q HEAD -- crates
}
compiles() {
  if cargo check --locked -p ade-core $F --lib --profile test > run.log 2>&1; then echo "ARM COMPILES"
  else grep -aA8 -E '^error' run.log | head -60; echo "ARM DOES NOT COMPILE"; failed=1; fi
}
# The product of the reviewed head, with the cases of this one.
older() {
  git cat-file -e "$REVIEWED^{commit}" 2>/dev/null || git fetch -q --depth=1 origin "$REVIEWED" || exit 1
  git checkout -q "$REVIEWED" -- $C/pty/brought_back.rs $C/accounts/moves.rs $C/accounts/claude_question.rs || exit 1
  git reset -q
}
case $PART in red-*)
  if [ -z "${DRY:-}${CHECK:-}" ]; then CHECK=1 bash "$0" || { echo "an arm does not compile, none is run"; exit 1; }; fi ;;
esac
REVIEWED=8afb2989a67a8f352b4cd2e1e3f8f18702a0a74e
C=crates/ade-core/src
B=$C/pty/brought_back.rs
M=$C/accounts/moves.rs
A=brought_back::persons_answer
back=a_silence_after_a_sign_out_brings_no_older_line_back
word=a_sign_out_ends_the_word_of_an_answer_that_waits
other=an_answer_with_an_old_line_takes_no_word_from_another
earlier=an_answer_beside_the_line_of_an_earlier_silence_waits_and_comes_once
known=a_sign_out_told_beside_another_payer_ends_what_was_known
hears=a_dialogue_hears_only_of_the_answer_given_beside_the_line
money="brought_back::signed_out::$back $A::$word $A::$other brought_back::signed_out_limits::$known"
L=brought_back::signed_out_limits
key=a_sign_out_heard_beside_a_key_counts_once_the_key_is_gone
late=a_late_word_about_the_sign_in_before_does_not_reach_the_tab
new="a new answer goes without a sign-in"
case $PART in
brought)
  cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  for round in 1 2 3; do echo "=== ROUND $round"; run --no-fail-fast --lib -- brought_back; done ;;
payers)
  run --no-fail-fast --lib -- accounts:: account_plan::standing account_plan::paid_sign_in ;;
red-three)
  only="$A::$key $L::$late"
  older; half "0 the product of 8afb2989a" "$key=beside the key: true: $new" "$late=an old answer on the tab"
  [ "$RUNNER_OS" = Windows ] && exit "$failed"
  only="$A::$key"
  change $B 'signed_out = why.map(|why| (why, signed_in.clone()));' 'let _ = why;'
  half "1 what the client says beside a key is lost" "$key=beside the key: true: $new"
  change $B 'signed_out = question.signed_out.clone();' 'signed_out = None;'
  half "2 a key that was there first ends the sign-out" "$key=beside the key: false: $new"
  only="$L::$late"
  change $M 'return of_this_one.unwrap_or(true).then_some(said);' 'return Some(said);'
  half "3 a late word reaches the tab" "$late=an old answer on the tab" ;;
esac
exit "$failed"
