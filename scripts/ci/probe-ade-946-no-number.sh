#!/usr/bin/env bash
# Probe for the answers to the review of the rule for an account without a number (ADE-946), on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -120; failed=1; fi
}
# change <file> <text that stands there once> <what stands there instead>
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
told() { grep -aE "^(test |the reset |no payer|the plan named|without a number|with room)" run.log | cut -c1-600; }
a=crates/ade-core/src/store/accounts.rs
g=crates/ade-core/src/accounts/gate.rs
m=crates/ade-core/src/accounts/moves.rs
r=crates/ade-core/src/pty/lifecycle/roles/recovery.rs
MONTH=an_account_whose_month_is_used_up_is_refused_until_the_reset_that_was_told
ONCE=the_client_is_asked_once_between_the_press_and_the_start
PAYER=a_person_starts_nobody_by_name_without_a_number_where_no_payer_is_known
MOVE=a_move_by_hand_goes_to_no_account_without_a_number
RECOVERY=a_recovery_goes_to_no_account_without_a_number
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- "$@" --nocapture; told
  git checkout -q HEAD -- crates
}
month() { change $a " OR m.resets_at > ?3)\"," " OR ?3 < 0)\","; }
untold() { change $g "            Payer::Key | Payer::Untold => false," "            Payer::Untold => gates.asked(),
            Payer::Key => false,"; }
unasked() { change $g "                    let unread = !first
                        && self" "                    let unread = (first || !first)
                        && self"; }
pressed() {
  change $m "self.check_start_gates(id, request.project, Gates::Strict)?;" "self.check_start_gates(id, request.project, Gates::Pressed)?;"
  change $r "                gates_judged: admission.by_time,
                gates: Gates::Strict," "                gates_judged: admission.by_time,
                gates: Gates::Pressed,"
}
room() { change $m "        let Some(mut reading) = reading else {
            return LimitVerdict::Unknown;" "        let Some(mut reading) = reading else {
            return LimitVerdict::Room;"; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $MONTH $ONCE $PAYER $MOVE $RECOVERY --nocapture; told
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
wizard)
  run --no-fail-fast --test project_create ;;
halves)
  month; half "month: an ended agent counts for a week, whatever reset it told" $MONTH $ONCE $PAYER
  untold; half "untold: an unknown payer passes for a start that somebody asked for" $MONTH $ONCE $PAYER
  unasked; half "unasked: the client is not asked before its silence counts for nothing" $MONTH $ONCE $PAYER
  failed=0 ;;
moves)
  pressed; half "pressed: the gates of a move and of a recovery are those of a person's press" $MOVE $RECOVERY account_plan::standing::limit_move:: account_plan::old_numbers:: no_move_and_no_recovery reboot
  pressed; room; half "room: and no reading counts as room for a move" $MOVE $RECOVERY
  failed=0 ;;
esac
exit "$failed"
