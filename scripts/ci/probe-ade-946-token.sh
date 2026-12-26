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
  run --no-fail-fast --lib -- an_agent_starts_on_its_account_without_a_number --nocapture
  grep -aE "^(silent|api_key|the plan after)" run.log | cut -c1-700
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: account_plan::never_numbered:: account_plan::all_accounts:: ;;
rest) run --no-fail-fast --lib -- pty:: usage:: recovery supervisor:: ipc::control::tests::moves
  run --no-fail-fast --test ade_cli --test account_plan_editor --test project_create ;;
plan) run --no-fail-fast --lib -- account_plan:: accounts:: store:: pick:: ;;
red)
  q=crates/ade-core/src/accounts/claude_question.rs
  C="an_agent_without_a_name_starts_only an_agent_starts_on_its_account_without_a_number"
  echo "=== RED 1: the question without the new arm"
  sed -i '/^            Asked::Said(Some(Said::Named), turn) if unpressed => turn,$/d; /^        let unpressed = start == Start::Unpressed;$/d' $q; git diff -U0 -- crates | grep -a "^[-+@]"
  run --no-fail-fast --lib -- $C --nocapture; grep -aE "^(silent|api_key|the plan after)" run.log | cut -c1-500
  run --no-fail-fast --test ade_cli -- a_pm_starts_a_missing_or_waiting_lead_with_lead_rights
  git checkout -q HEAD -- crates
  echo "=== RED 2: an account whose client named a key before is no longer such a start"
  sed -i 's/^            Asked::Said(Some(Said::Named), turn) if unpressed => turn,$/            Asked::Said(Some(Said::Named), turn) if start == Start::Unpressed => turn,/; /^        let unpressed = start == Start::Unpressed;$/d' $q; git diff -U0 -- crates | grep -a "^[-+@]"
  run --no-fail-fast --lib -- $C --nocapture; grep -aE "^(silent|api_key|the plan after)" run.log | cut -c1-500
  git checkout -q HEAD -- crates
  failed=0 ;;
esac
exit "$failed"
