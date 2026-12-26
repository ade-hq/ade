#!/usr/bin/env bash
# Probe for ADE-946, on its own branch only.
set -uo pipefail
failed=0
run() {
  echo "=== $*"
  cargo test --locked -p ade-core "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  grep -aE "^test result|^test .*(FAILED|all_accounts|wizards_first|new_project)" run.log
  if ((status)); then
    if grep -q '^error' run.log; then grep -aA14 '^error' run.log | head -200; fi
    sed -n '/^failures:/,$p' run.log | grep -aE "^---- |panicked at|assertion |left|right|waiting for|error|^    |code" | cut -c1-600 | head -160
    failed=1
  fi
}
# A half counts only when its test ran and failed: a build that breaks proves nothing.
red() {
  grep -q '^test result: FAILED' run.log || { echo "the half did not fail as a test"; exit 1; }
}
store=crates/ade-core/src/store/account_plan.rs
case $PART in
library) run --features sandbox --lib -- account_plan:: store:: usage:: pick:: accounts:: wire:: ipc::tests introduction:: ;;
files)
  run --features test-loopback,sandbox --no-fail-fast --test project_create --test project_plan \
    --test store_control --test store_creations --test store_database --test store_handovers \
    --test store_tasks --test handover_flow --test account_plan_editor
  ;;
halves)
  # The person's word is not looked at: the case has to be red on the person's agent.
  perl -0pi -e 's/Ok\(self\s*\.role_choice\(role\)\?\s*\.is_none_or\(\|\(_, chosen\)\| chosen != account\)\)/let _ = role; Ok(true)/' "$store"
  git diff --quiet -- "$store" && { echo "the half did not apply"; exit 1; }
  run --features sandbox --lib -- all_accounts::only_an_account
  red
  failed=0
  git checkout -q HEAD -- "$store"
  # New projects as before: the wizard's case has to be red on the project's accounts.
  perl -0pi -e 's/None if subscriptions\(connection\)\?\.is_empty\(\) =>/None if true =>/' "$store"
  git diff --quiet -- "$store" && { echo "the half did not apply"; exit 1; }
  run --features test-loopback,sandbox --test project_create the_wizards_first_agent
  red
  failed=0
  ;;
unread_red)
  # The cases of a new person, whose limits nobody has read, on the limit check before the fix.
  git checkout -q bd7abc54b2607dd832f200a5891a2461f0167c9c -- crates/ade-core/src/accounts/gate.rs || exit 1
  run --features sandbox --lib -- all_accounts::the_first_agent_starts_by_hand all_accounts::a_pm_starts_a_worker
  red
  run --features test-loopback,sandbox --test project_create the_wizards_first_agent
  red
  failed=0
  ;;
rest)
  run --features sandbox --lib -- --skip account_plan:: --skip store:: --skip usage:: --skip pick:: \
    --skip accounts:: --skip wire:: --skip ipc::tests --skip introduction::
  ;;
cases)
  run --features sandbox --lib -- all_accounts:: account_plan::new_project
  run --features test-loopback,sandbox --test project_create
  ;;
esac
exit "$failed"
