#!/usr/bin/env bash
# Probe for the bounds of the token in ADE-946, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -120; fi
  if ((status)); then failed=1; fi
}
T="a_lead_on_a_token a_lead_starts_nobody_on_the_token no_move_and_no_recovery_brings an_agent_starts_on_its_account_without an_agent_that_names_its_own_account_with an_agent_starts_nobody_on_its_account"
told() { grep -aE "^(stored|possible|unknown|never asked|after a restart|the recovery waits|first,|on-|after-|named|not named|no way named|the plan after|silent|api_key)" run.log | cut -c1-420; }
m=crates/ade-core/src/accounts/moves.rs
p=crates/ade-core/src/pty/lifecycle/managed_plan.rs
b=crates/ade-core/src/accounts/billing_route.rs
w=crates/ade-core/src/wire/accounts.rs
c=crates/ade-core/src/control/consent.rs
g=crates/ade-core/src/accounts/gate.rs
# change <file> <line that stands there once> <what stands there instead>
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
half() {
  echo "=== $1"; git diff -U0 -- crates | grep -a "^[-+@]"
  run --no-fail-fast --lib -- $T --nocapture; told
  git checkout -q HEAD -- crates
}
silence() { change $m "                Ok(Live::NoAnswer) | Err(_) => {
" "                Ok(Live::NoAnswer) | Err(_) => {
                    if whose == Whose::AgentsOwn { return Ok(()); }
"; }
settings() { change $b "fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str, token: bool) -> bool {
" "fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str, token: bool) -> bool {
    if token { return true; }
"; }
memory() { change $m "Some(live) if whose == Whose::AgentsOwn && names_a_token(row, &live) => Ok(())," "Some(_) if whose == Whose::AgentsOwn => Ok(()),"; }
overage() { change $w "self.has_no_plan() || self.overage != AccountOverage::None" "self.has_no_plan()"; }
consent() { change $c "if account.account.overage != AccountOverage::None {" "if account.account.overage != AccountOverage::None && false {"; }
named() { change $g "Payer::Token => matches!(gates, Gates::Pressed | Gates::AskedOnOwn)," "Payer::Token => gates.asked(),"; }
again() { change $p "    if pick.on_own_token()
        || pick.plan()" "    if true || pick.on_own_token()
        || pick.plan()"; }
core() {
  change $p "if asker != Asker::Core && matches!(decision.outcome, pick::Outcome::Refused { .. }) {" "if matches!(decision.outcome, pick::Outcome::Refused { .. }) {"
  change $p "let token = works_on.as_ref() == Some(&row.account.id)
                && service" "let token = (works_on.is_some() || works_on.is_none())
                && service"
}
route() { change $m "_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}" "_ if names_a_token(row, &live) => {}"; }
untold() { change $m "                _ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}
" "                SignInState::SignedIn if live.method.is_none() => {}
                _ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}
"; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
whole)
  run --no-fail-fast --lib -- $T --nocapture; told
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
windows)
  run --no-fail-fast --lib -- a_lead_on_a_token_goes_by no_move_and_no_recovery_brings --nocapture; told ;;
who)
  silence; half "HALF silence: a client that was asked and says nothing passes for the own account"
  settings; half "HALF settings: what the settings name does not count for the own account"
  memory; half "HALF memory: a key that the client named does not count in a folder never asked"
  failed=0 ;;
bounds)
  overage; half "HALF overage 1: extra charges do not count for who may be chosen"
  overage; consent; half "HALF overage 2: nor for the question to the person"
  named; half "HALF named: a token without a number passes for an agent that names the account"
  again; half "HALF again: no second choice once the client names the token"
  failed=0 ;;
core)
  core; half "HALF core 1: the choice of a move and a recovery lets the token in"
  core; route; half "HALF core 2: and the question who pays there takes a token"
  untold; half "HALF untold: a client that names no way of signing in passes"
  failed=0 ;;
esac
exit "$failed"
