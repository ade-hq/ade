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
case $PART in red-*)
  if [ -z "${DRY:-}${CHECK:-}" ]; then CHECK=1 bash "$0" || { echo "an arm does not compile, none is run"; exit 1; }; fi ;;
esac
B=crates/ade-core/src/pty/brought_back.rs
S=brought_back::signed_out
out=a_sign_in_outside_adehq_ends_the_line_at_the_next_question_also_after_a_silence
case $PART in
outside)
  cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- "$S::$out"
  done ;;
macos)
  cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  run --no-fail-fast --lib -- brought_back ;;
red-outside)
  only="$S::$out"
  change $B 'let signed_out = signed_out.or_else(|| self.signed_out.filter(|_| same.is_some()));' 'let _ = &same;'
  half "a silence takes the place of a sign-out" "$out=after the silence"
  # The trap of a system where the new sign-in looks like the old one.
  change $B '                Said::Plan(signed_in) => {
                    let at = now();' '                Said::Plan(about)
                    if question.signed_out.is_some()
                        && question.silent.as_ref().is_some_and(|(_, then)| *then == about) =>
                {
                    signed_out = question.signed_out;
                    Some(about)
                }
                Said::Plan(signed_in) => {
                    let at = now();'
  change $B '        if service.plan_just_named(row) {
            return true;' '        if (self.silence(service, row)).is_some_and(|one| one.signed_out.is_some()) {
            return false;
        }
        if service.plan_just_named(row) {
            return true;'
  half "the word of the plan counts only for a sign-in that looks new" "$out=seen: false" ;;
esac
exit "$failed"
