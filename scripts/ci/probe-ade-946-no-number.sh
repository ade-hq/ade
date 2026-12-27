#!/usr/bin/env bash
# Probe for ADE-969: a client that is asked for its status alone and says nothing.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(FAILED|ok)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA16 "panicked at" run.log | head -150; failed=1; fi
  echo "--- told"; grep -aE "^(a key |control, |at the stop|the person's start|[0-9]+ questions)" run.log | cut -c1-900
}
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8", newline="\n").write(text.replace(old, new))
PY
}
L=crates/ade-core/src/pty/lifecycle
O=silent_sign_in::
N=in_a_folder_of_an_organisation
half() { echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; run --no-fail-fast --lib -- $O $N --nocapture; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $O $N what_decides_the_start_after_a_stop --nocapture ;;
families)
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: accounts:: stopped_work:: account_plan::unread_wait account_plan::kept_reserve account_plan::overloaded ;;
half-session)
  change $L/moves.rs "if at_limit
                && let Some(Err(cause)) = &admitted" "if false
                && let Some(Err(cause)) = &admitted"
  half "session: the word at the stop does not count for the rest of the try" ;;
half-hour)
  change $L/managed_plan/silence.rs "if once || goes_by_stored(&row) {" "if false && (once || goes_by_stored(&row)) {"
  half "hour: such a client is asked for the whole hour" ;;
half-end)
  change $L/managed_plan/silence.rs "if known.unanswered.is_some() && known.until.is_some()" "if false && known.unanswered.is_some() && known.until.is_some()"
  half "end: the one look does not end the wait by itself" ;;
rounds)
  for round in 1 2 3; do echo "### round $round"; run --no-fail-fast --lib -- $O $N --nocapture; done ;;
windows)
  run --no-fail-fast --lib -- $O $N --nocapture ;;
esac
exit "$failed"
