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
told() { grep -aE "^(told by a session|not asked yet|the client says|Key,|Silent,|Plan,|Key:|ProjectKey:|the plan of the first|the first project)" run.log | cut -c1-600; }
m=crates/ade-core/src/accounts/moves.rs
u=crates/ade-core/src/accounts/claude_usage.rs
g=crates/ade-core/src/accounts/gate.rs
p=crates/ade-core/src/pty/lifecycle/managed_plan.rs
NEW="a_plan_whose_numbers_a_session_told a_reset_on_a_plan_whose_numbers a_plan_of_an_organisation_without_told a_lead_on_a_token_whose_numbers"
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
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- $NEW --nocapture; told
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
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
