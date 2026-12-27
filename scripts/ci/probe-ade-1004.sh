#!/usr/bin/env bash
# Probe for the answers to the outside rounds r7 to r9 (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
W=crates/ade-core/src/supervisor/window_close.rs
R=crates/ade-core/src/pty/lifecycle/roles.rs
C=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in/unpressed/reopened.rs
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
print("never fell:", sorted(set(due) - set(fell)))
sys.exit(not good)
PY
  then echo "HALF RED: exactly the named cases fell, on the named words"; failed=$before
  else echo "HALF PROVES NOTHING"; failed=1; fi
  git checkout -q HEAD -- crates
}
both() { echo "$1_claude=$2" "$1_codex=$2"; }
line=a_key_named_while_a_press_is_in_line_starts_nobody
beside=adehq_starts_nobody_beside_an_admitted_press
hidden=a_setting_that_hides_who_pays_while_a_press_is_in_line_starts_nobody
told='right: "conflict"'
A=crates/ade-core/src/accounts
later=a_key_named_after_a_pressed_start_is_shown_at_the_account
unheard="no open window heard of the key"
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- unpressed::reopened::pressed::
  done ;;
halves)
  only=$later
  run --no-fail-fast --lib -- $later
  change $A/sign_in.rs "if !self.accounts.proofs.told(row, live) {" "if row.removed_at.is_none() || !self.accounts.proofs.told(row, live) {"
  half "what the client says is not remembered" "${later}_claude=$unheard"
  change $A/sign_in.rs "if !self.accounts.proofs.told(row, live) {" "if row.removed_at.is_none() || !self.accounts.proofs.told(row, live) {"
  change $A/moves.rs "                self.store_live_sign_in(row, live)
" "                if row.removed_at.is_none() { Ok(()) } else { self.store_live_sign_in(row, live) }
"
  half "nor is it stored for Codex" "${later}_claude=$unheard" "${later}_codex=$unheard" ;;
window)
  only=a_start_from_a_silent_row
  change $W "        if settled {
            self.publish_reopened();" "        if settled && line.is_some() {
            self.publish_reopened();"
  half "the open window does not hear of the start" "a_start_from_a_silent_row_ends_the_row_at_once=the open window still shows the row" ;;
beside)
  only="$beside in_line_starts_nobody"
  change $W "if marks.pressed.contains(&own) {" "if false && marks.pressed.contains(&own) {"
  began=$SECONDS
  half "adehq's own look goes by no press" $(both $beside "try_recv().is_err()")
  echo "it ended by itself, with the build after $((SECONDS - began)) s" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
