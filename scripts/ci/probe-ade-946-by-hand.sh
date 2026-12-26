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
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -120; fi
  if ((status)); then sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -300; failed=1; fi
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
hand)
  run --no-fail-fast --test project_create
  run --no-fail-fast --lib -- never_numbered:: account_plan::all_accounts::
  kept=$failed
  echo "=== RED: the wizard's refusal names nobody"
  sed -i '/^pub(crate) fn first_account/,/^}/{/criteria.name_by_hand(service, &store, &mut failure)?;/d}' crates/ade-core/src/pty/lifecycle/managed_plan.rs
  sed -i '/^pub(crate) fn first_account/,/^}/s/let mut failure = no_room/let failure = no_room/' crates/ade-core/src/pty/lifecycle/managed_plan.rs
  git diff -U0 -- crates | grep -a "^[-+@]"
  run --no-fail-fast --test project_create -- the_wizard_names_the_account_that_only_the_person_starts
  failed=$kept ;;
esac
exit "$failed"
