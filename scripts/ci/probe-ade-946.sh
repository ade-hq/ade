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
library) run --features sandbox --lib -- account_plan:: ;;
stores)
  run --features sandbox --lib -- store:: usage:: pick:: accounts:: wire:: ipc::tests introduction:: \
    --skip account_plan::
  ;;
files)
  run --features test-loopback,sandbox --no-fail-fast --test project_create --test project_plan \
    --test store_control --test store_creations --test store_database --test store_handovers \
    --test store_tasks --test handover_flow --test account_plan_editor
  ;;
red)
  # The case of round 4 on the product just before its change: it has to fail as a test.
  before=$(git rev-parse edf0cfcbe)
  files=$(git diff --name-only "$before" HEAD -- crates/ade-core/src | grep -v /tests/)
  echo "$files"
  git checkout -q "$before" -- $files || exit 1
  run --features sandbox --lib -- all_accounts::a_draft_of_all_accounts
  red
  failed=0
  ;;
clippy)
  cargo clippy --locked --workspace --all-targets -- -D warnings || failed=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || failed=1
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
