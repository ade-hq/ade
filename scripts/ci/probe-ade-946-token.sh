#!/usr/bin/env bash
# Probe for a token that starts only by its name (ADE-946), on its own branch only.
set -uo pipefail
failed=0
broken=0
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
told() { grep -aE "^(test |a reading |the token |an open |possible|unknown|none, |Antigravity first|after a restart)" run.log | cut -c1-900; }
m=crates/ade-core/src/pty/lifecycle/managed_plan.rs
NAME=a_token_that_nobody_answered_for_starts_only_by_its_name
GOES=a_session_goes_on_where_a_token_came_after_its_start
WIZARD=the_first_agent_goes_to_a_token_only_when_the_person_names_it
LEAD=a_lead_on_a_token_starts_nobody_where_extra_charges_are_not_ruled_out
OPEN=an_open_account_starts_beside_a_token_without_extra_charges
BESIDE=a_lead_on_a_token_starts_on_it_beside_an_account_nobody_answered_for
a=crates/ade-core/src/pty/lifecycle/roles_approval.rs
PRESS=a_person_starts_on_the_only_antigravity_account_whatever_they_said_of_charges
ASKS=an_agent_starts_on_antigravity_only_after_the_person_was_asked
UNHID=antigravity_without_extra_charges_hides_no_unchecked_account
SAYS=a_refused_start_says_who_can_start_on_the_account_that_waits_for_its_name
CLI=role_start_says_who_can_start_on_the_account_left_to_a_name
answered() { change $m "|| unseen && free) && !by_name" ") && !by_name"; }
taken() { change $m "_ if unseen => false," "_ if unseen && id.is_empty() => false,"; }
silent() { change $a "&& self.open" "&& self.open && self.new_role && !self.new_role"; }
nobody() { change $m "if *asker == Asker::Core || self.plan" "if *asker != Asker::Person || self.plan"; }
asks() { change $m $')?\n                .is_empty()\n' $')?\n                .is_empty() && label.is_empty()\n'; }
cli() { run --no-fail-fast --test ade_cli -- named_model:: --nocapture; }
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- "$@" --nocapture; told; ran
  git checkout -q HEAD -- crates
}
ran() {
  if grep -aqE "^test result: FAILED" run.log; then echo "HALF RED: a case ran and fell"; else echo "HALF PROVES NOTHING: no case fell"; broken=1; fi
}
any() { change $m "payer() == Payer::Token && own != Some(id);" "payer() == Payer::Token && own != Some(id) && id.is_empty();"; }
hides() { change $m "if does(client) && taken && free" "if does(client) && (taken || !id.is_empty()) && free"; }
elsewhere() { change $m "works_on.as_deref() == Some(id)," "works_on.as_deref() == Some(id) && id.is_empty(),"; }
own() { change $m "payer() == Payer::Token && own != Some(id);" "payer() == Payer::Token && own != Some(\"\");"; }
A=account_plan
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $PRESS $ASKS $UNHID $SAYS unseen_payer:: antigravity_and_opencode_never_show_who_pays --nocapture; told
  cli
  run --no-fail-fast --lib -- $A::all_accounts:: $A::never_numbered:: $A::new_project:: $A::choice:: $A::kept_client:: $A::who_chose:: $A::failed_answers:: ;;
payers)
  run --no-fail-fast --lib -- no_move_and_no_recovery_brings_an_agent --nocapture; told
  run --no-fail-fast --lib -- $A::paid_sign_in:: $A::past_sessions:: $A::unknown_cost:: $A::dispatch_wake:: ;;
halves-rule)
  answered; half "answered: an answer makes the account nobody's" $PRESS $ASKS
  taken; half "taken: Antigravity counts as an account the plan takes" $UNHID
  silent; half "silent: the agent is not asked who pays" $ASKS
  failed=$broken ;;
halves-said)
  nobody; echo "=== HALF nobody: an agent hears no way out"; git diff -U0 -- crates | grep -a "^[-+@]"
  run --no-fail-fast --lib -- $SAYS --nocapture; told; ran; cli; ran; git checkout -q HEAD -- crates
  asks; half "asks: nobody is told that the person is asked" $SAYS
  hides; half "hides: a token without extra charges counts as a checked account" $OPEN $WIZARD
  failed=$broken ;;
esac
exit "$failed"
