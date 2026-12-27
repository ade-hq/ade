#!/usr/bin/env bash
# Probe for a key known before the last look (ADE-1059), on its own branch only.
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
C=crates/ade-core/src
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1
  CI=1 bun run test:ui src/accounts || failed=1 ;;
cases) for round in 1 2 3; do echo "=== ROUND $round"; run --no-fail-fast --lib -- known_before; done ;;
paid) run --no-fail-fast --lib -- paid_sign_in ;;
beside) run --no-fail-fast --lib -- unseen_payer:: standing::restart standing::goes_on notifications:: supervisor:: recovery ;;
# The test files of the crate: what the windows get is held there.
outer) run --no-fail-fast --test '*' ;;
native) run --no-fail-fast --lib -- known_before last_look unseen_payer:: ;;
halves)
  only=known_before
  n=a_key_named_to_the_recovery_is_told_as_its_reason
  change $C/accounts/moves.rs "let shown = (self.accounts.proofs.named_key(&row))" "let shown = None"
  half "the word of the client is not looked at" "${n}_claude=the tab names the key" "${n}_codex=the tab names the key"
  change $C/accounts/moves.rs "(row.account.payer() == Payer::Key).then_some(row.account.sign_in)" "None"
  half "the stored key is not looked at" "a_key_stored_before_the_recovery_is_told_as_its_reason=the tab names the key"
  change $C/pty/lifecycle/roles.rs "service.key_shown_at(store, &account)?" "service.key_shown_at(store, &account)?.or(Some(0))"
  half "every end that no plan pays for counts as a key" "an_end_without_a_key_from_the_client_keeps_the_general_reason=the tab names no key" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
