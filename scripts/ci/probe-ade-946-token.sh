#!/usr/bin/env bash
# Probe for a token that starts only by its name (ADE-946), on its own branch only.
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
told() { grep -aE "^(test |a reading |the token |an open |possible|unknown)" run.log | cut -c1-900; }
m=crates/ade-core/src/pty/lifecycle/managed_plan.rs
NAME=a_token_that_nobody_answered_for_starts_only_by_its_name
GOES=a_session_goes_on_where_a_token_came_after_its_start
WIZARD=the_first_agent_goes_to_a_token_only_when_the_person_names_it
LEAD=a_lead_on_a_token_starts_nobody_where_extra_charges_are_not_ruled_out
OPEN=an_open_account_starts_beside_a_token_without_extra_charges
BESIDE=a_lead_on_a_token_starts_on_it_beside_an_account_nobody_answered_for
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- "$@" --nocapture; told
  git checkout -q HEAD -- crates
}
any() { change $m "payer() == Payer::Token && own != Some(id);" "payer() == Payer::Token && own != Some(id) && id.is_empty();"; }
hides() { change $m "if does(client) && taken && crate" "if does(client) && (taken || !id.is_empty()) && crate"; }
elsewhere() { change $m "works_on.as_deref() == Some(id)," "works_on.as_deref() == Some(id) && id.is_empty(),"; }
own() { change $m "payer() == Payer::Token && own != Some(id);" "payer() == Payer::Token && own != Some(\"\");"; }
A=account_plan
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $NAME $GOES $WIZARD $LEAD $OPEN $BESIDE --nocapture; told
  run --no-fail-fast --lib -- $A::all_accounts:: $A::never_numbered:: $A::new_project:: $A::choice:: $A::kept_client:: $A::who_chose:: ;;
payers)
  run --no-fail-fast --lib -- $A::paid_sign_in:: $A::past_sessions:: $A::unknown_cost:: ;;
halves)
  any; half "any: a token is taken like any open account" $NAME $WIZARD $LEAD
  hides; half "hides: a token without extra charges counts as a checked account" $OPEN $WIZARD
  elsewhere; half "elsewhere: the agent on the token is as any other" $BESIDE $LEAD
  failed=0 ;;
esac
exit "$failed"
