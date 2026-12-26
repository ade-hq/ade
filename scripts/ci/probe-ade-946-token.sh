#!/usr/bin/env bash
# Probe for the join of ADE-946 with ADE-969 and the token commit, on its own branch only.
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
cases)
  run --no-fail-fast --lib -- a_lead_on_a_token a_lead_starts_nobody_on_the_token a_lead_starts_no_other_agent_where_a_token --nocapture
  grep -aE "^(stored|a new session|Token,|Plan,)" run.log | cut -c1-700
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
rest) run --no-fail-fast --lib -- pty:: usage:: recovery supervisor:: ipc::control::tests::moves
  run --no-fail-fast --test ade_cli --test account_plan_editor --test project_create ;;
plan) run --no-fail-fast --lib -- account_plan:: accounts:: store:: pick:: ;;
red)
  m=crates/ade-core/src/pty/lifecycle/managed_plan.rs
  T="a_lead_on_a_token a_lead_starts_nobody_on_the_token a_lead_starts_no_other_agent_where_a_token"
  echo "=== RED 1: the core without the exception"
  sed -i 's/ if scan.new_agent \&\& plan.plan.accounts.is_some() => own,/ if false \&\& scan.new_agent \&\& plan.plan.accounts.is_some() => own,/' $m; git diff --stat
  run --no-fail-fast --lib -- $T
  git checkout -q HEAD -- crates
  echo "=== RED 2: the exception in a project with a list of its own"
  sed -i 's/ if scan.new_agent \&\& plan.plan.accounts.is_some() => own,/ if scan.new_agent => own,/' $m; git diff --stat
  run --no-fail-fast --lib -- $T
  git checkout -q HEAD -- crates
  echo "=== RED 3: nobody asks the client right before the start"
  sed -i 's/^        service.check_own_payer(&row, cwd, billing)$/        Ok(())/' $m; git diff --stat
  run --no-fail-fast --lib -- $T
  git checkout -q HEAD -- crates
  echo "=== RED 4: the token stands among the others from the start"
  sed -i 's/^        token_admitted: false,$/        token_admitted: true,/' $m; git diff --stat
  run --no-fail-fast --lib -- $T
  git checkout -q HEAD -- crates
  failed=0 ;;
esac
exit "$failed"
