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
# The mended scene many times, its neighbours beside it as in the red run, and then the old numbers:
# the core's own question goes out, and its answer must bring the refusal of the red run.
scene)
  only=way_back_of_a_move
  for round in 1 2 3 4 5 6 7 8 9 10; do echo "=== ROUND $round"; run --no-fail-fast --lib -- $only; done
  for round in 1 2 3; do echo "=== BESIDE $round"; run --no-fail-fast --lib -- known_before last_look unseen_payer::; done
  change $C/ipc/control/tests/account_plan/paid_sign_in/unpressed/reopened/last_look.rs \
    "            self.own.reading(&self.core, 100, now() + HOUR);
            // Codex's own record" \
    "            self.own.reading_at(&self.core, 100, now() + HOUR, now() - MINUTE);
            // Codex's own record"
  half "the full numbers are a minute old" "a_key_before_the_last_look_holds_the_way_back_of_a_move_codex=not_at_limit" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
