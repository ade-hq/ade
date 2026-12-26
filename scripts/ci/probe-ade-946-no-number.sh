#!/usr/bin/env bash
# Probe for the rule of ADE-946 for an account without a number, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -300; failed=1; fi
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- never_numbered:: --nocapture
  grep -a "without a name\|an agent names it" run.log | cut -c1-900
  run --no-fail-fast --lib -- account_plan::all_accounts:: account_plan::old_numbers:: account_plan::paid_sign_in:: account_plan::failed_answers:: account_plan::unknown_cost:: ;;
cli) run --no-fail-fast --test ade_cli --test account_plan_editor --test project_create ;;
plan) run --no-fail-fast --lib -- account_plan:: accounts:: store:: ;;
red)
  g=crates/ade-core/src/accounts/gate.rs; a=crates/ade-core/src/store/accounts.rs
  echo "=== RED 1: the core without the rule"
  sed -i 's/^        let pays = match row.account.payer() {$/        let pays = false \&\& match row.account.payer() {/' $g; git diff --stat
  run --no-fail-fast --lib -- never_numbered::
  run --no-fail-fast --test ade_cli -- a_pm_starts_a_missing_or_waiting_lead_with_lead_rights
  git checkout -q HEAD -- crates
  echo "=== RED 2: the record without the mark"
  sed -i 's/^    Ok(stored.numbered$/    Ok(false/' $a; git diff --stat
  run --no-fail-fast --lib -- numbers_that_a_later_failure_takes_away
  git checkout -q HEAD -- crates
  failed=0 ;;
esac
exit "$failed"
