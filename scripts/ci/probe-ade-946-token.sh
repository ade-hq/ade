#!/usr/bin/env bash
# Probe for the question who pays on a plan without limits (ADE-969) and the first agent without a number (ADE-946), on its own branch only.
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
told() { grep -aE "^(told by a session|not asked yet|the client says|Key,|Silent,|Plan,|Key:|ProjectKey:|stored |possible|unknown|named|not named|no way named|the plan after|B: |the plan of the first|the first project)" run.log | cut -c1-600; }
m=crates/ade-core/src/accounts/moves.rs
u=crates/ade-core/src/accounts/claude_usage.rs
g=crates/ade-core/src/accounts/gate.rs
p=crates/ade-core/src/pty/lifecycle/managed_plan.rs
NEW="a_plan_whose_numbers_a_session_told a_reset_on_a_plan_whose_numbers a_plan_of_an_organisation_without_told a_lead_on_a_token_whose_numbers"
T="a_lead_on_a_token a_lead_starts_nobody_on_the_token an_agent_starts_on_its_account_without an_agent_that_names_its_own_account_with an_agent_starts_nobody_on_its_account"
q=crates/ade-core/src/accounts/claude_question.rs
s=crates/ade-core/src/accounts/sign_in.rs
c=crates/ade-core/src/control/consent.rs
n=crates/ade-core/src/ipc/control/tests/account_plan/never_numbered.rs
FIRST=the_wizards_first_agent_starts_on_the_only_subscription
half() {
  echo "=== $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast "$@" --nocapture; told
  git checkout -q HEAD -- crates
}
stored() { change $m " && !claude_usage::told_since_refused(row) {" " {"; }
wider() { change $u "    told && matches!(" "    (told || !told) && matches!("; }
person() { change $g "Payer::Plan => gates.asked()," "Payer::Plan => false,"; }
unread() { change $p "    if let Some(account) = unread {" "    if let Some(account) = unread.filter(|_| false) {"; }
named() { change $g "Payer::Token => matches!(gates, Gates::Pressed | Gates::AskedOnOwn)," "Payer::Token => gates.asked(),"; }
untold() {
  change $s "    auth_method: Method,
" "    #[serde(default = \"plan\")]
    auth_method: Method,
"
  change $s "#[derive(Deserialize)]
#[serde(untagged)]
enum Expiry {" "fn plan() -> Method {
    Method::Subscription
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expiry {"
}
asks() { change $q "        self.denied(row).is_some_and(|live| {
            let mut account" "        self.denied(row).filter(|_| false).is_some_and(|live| {
            let mut account"; }
memory() { change $m "Some(live) if whose == Whose::AgentsOwn && names_a_token(row, &live) => Ok(())," "Some(_) if whose == Whose::AgentsOwn => Ok(()),"; }
consent() { change $c "if account.account.overage != AccountOverage::None {" "if account.account.overage != AccountOverage::None && false {"; }
# In the probe only: what is stored and what is answered, with the first set-up and with the one of now.
setups() {
  change $n "    // adehq asks for no numbers where a token is stored, so a stored reading stands here.
    own.reading(&case.core, 20, now() + HOUR);
" "    let stored = \"SELECT (SELECT reading FROM account_readings WHERE account_id = ?1)\";
    case.used(&own, 20);
    let answer = names(&mut pm, &case.project, \"first-set-up\", &own).await;
    let reading: Option<String> =
        (case.core.db().query_row(stored, params![own.id], |row| row.get(0))).unwrap();
    println!(\"B: the client would say 20, stored {reading:?}, answer {answer}\");
    own.reading(&case.core, 20, now() + HOUR);
    let reading: Option<String> =
        (case.core.db().query_row(stored, params![own.id], |row| row.get(0))).unwrap();
    println!(\"B: a stored reading, {reading:?}\");
"
  change $n "    println!(\"named, with room: {started}\");
    case.started_on(&started, &own);
    assert!(case.numbered(&own));
" "    println!(\"named, with room: {started}\");
    case.started_on(&started, &own);
    assert!(case.numbered(&own));

    let told = \"UPDATE account_readings SET reading = json_set(reading, '\$.source', 'claude_statusline')
                WHERE account_id = ?1\";
    assert_eq!(case.core.db().execute(told, params![own.id]).unwrap(), 1);
    let reading: Option<String> =
        (case.core.db().query_row(stored, params![own.id], |row| row.get(0))).unwrap();
    let started = names(&mut pm, &case.project, \"by-a-session\", &own).await;
    println!(\"B: told by the status line of a session, stored {reading:?}, answer {started}\");
    case.started_on(&started, &own);
"
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $NEW --nocapture; told
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
setups)
  setups; run --no-fail-fast --lib -- an_agent_that_names_its_own_account_with an_agent_starts_nobody_on_its_account --nocapture; told ;;
bounds)
  named; half "HALF named: a token without a number passes for an agent that names the account" --lib -- $T
  untold; half "HALF untold: a status without a way of signing in reads as the plan" --lib -- $T
  asks; memory; half "HALF memory: a key that the client named asks nobody and does not count" --lib -- $T
  consent; half "HALF consent alone: extra charges ask nobody" --lib -- $T
  failed=0 ;;
resets)
  run --no-fail-fast --lib -- announced_reset standing::restart:: ;;
wizard)
  run --no-fail-fast --test project_create -- $FIRST the_wizard_names_the_account_that_only --nocapture; told
  run --no-fail-fast --test project_create ;;
before)
  # The product before the mend, with the cases of now.
  old=434a7fc3808f556e5656abc0fc0607b8a097ba83 mend=e64ca4fd5fb72bd10535306e651e68ae689579b7
  t=crates/ade-core/src/ipc/control/tests/account_plan
  git rm -rq crates && git checkout -q $old -- crates contracts docs ui Cargo.toml Cargo.lock || exit 1
  git checkout -q $mend -- $t/paid_sign_in.rs $t/paid_sign_in/unpressed.rs $t/standing/restart.rs || exit 1
  git diff --stat $mend -- crates | cat
  run --no-fail-fast --lib -- $NEW --nocapture; told
  echo "BEFORE failed=$failed"; failed=0 ;;
asked)
  stored; half "HALF stored: such a plan goes by what is stored" --lib -- $NEW
  wider; half "HALF wider: it is asked without a told number too" --lib -- $NEW
  failed=0 ;;
first)
  person; half "HALF person: no exception for an account without a number" --test project_create -- $FIRST
  person; unread; half "HALF unread: and the plan of the project names no unread account" --test project_create -- $FIRST
  failed=0 ;;
esac
exit "$failed"
