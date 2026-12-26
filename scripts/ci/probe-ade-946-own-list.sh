#!/usr/bin/env bash
# Probe for the rule of ADE-946 for the token in a project with a list of its own, on its own branch only.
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
  if ((status)); then sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -300; failed=1; fi
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
list)
  m=crates/ade-core/src/pty/lifecycle/managed_plan.rs
  T="a_lead_on_a_token a_lead_starts_nobody_on_the_token a_lead_starts_no_other_agent_where_a_token"
  first() { sed -i 's/^        Asker::Agent(own) if scan.new_agent \&\& plan.plan.accounts.is_some() => own,$/        Asker::Agent(own) if scan.new_agent => own,/' $m; }
  second() { sed -i '/^pub(super) fn token_named/,/^}/{/^        || pick.plan().plan.accounts.is_none()$/d}' $m; }
  half() {
    echo "=== $1"; git diff -U0 -- crates | grep -a "^[-+@]"
    run --no-fail-fast --lib -- $T --nocapture
    grep -aE "^(stored (true|false), a number (true|false), a list|Token, another agent)" run.log | cut -c1-420
    git checkout -q HEAD -- crates
  }
  echo "=== WHOLE"; run --no-fail-fast --lib -- account_plan::paid_sign_in::; kept=$failed
  half "AS IT IS"; kept=$((kept | failed))
  first; half "HALF 1: works_on without the list"
  second; half "HALF 2: token_named without the list"
  first; second; half "HALF 3: both"
  failed=$kept ;;
esac
exit "$failed"
