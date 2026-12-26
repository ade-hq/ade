#!/usr/bin/env bash
# Probe for ADE-946, on its own branch only.
set -uo pipefail
run() {
  echo "=== $*"
  cargo test --locked -p ade-core --features sandbox "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  grep -aE "^test result|^test .*(FAILED|all_accounts|wizards_first)" run.log
  if ((status)); then
    if grep -q '^error' run.log; then grep -aA14 '^error' run.log | head -200; fi
    sed -n '/^failures:/,$p' run.log | grep -aE "^---- |panicked at|assertion |left|right|waiting for|error|^    |code" | cut -c1-600 | head -160
    failed=1
  fi
}
failed=0
if [[ $PART == library ]]; then
  run --lib -- account_plan:: store:: usage:: pick:: accounts:: wire:: ipc::tests
else
  run --test project_create --test project_plan --test store_control --test store_creations --test store_database \
    --test store_handovers --test store_tasks --test handover_flow --test account_plan_editor --no-fail-fast
fi
exit "$failed"
