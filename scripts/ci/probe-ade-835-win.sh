#!/usr/bin/env bash
# ADE-835 on Windows, on a probe branch only: one case, what the recovery and the notice see.
set -uo pipefail

name=ipc::control::tests::account_plan::standing::stopped_work::own_stops
name=$name::an_agent_that_waits_past_its_reset_has_the_new_time_in_its_record

cargo test --locked -p ade-core --features sandbox --lib --no-run || exit 1
for round in 1 2 3; do
  cargo test --locked -q -p ade-core --features sandbox --lib -- \
    --exact --nocapture "$name" > run.log 2>&1
  echo "=== round $round, exit $?"
  grep -a "835P\|^test result\|panicked at\|^  left\|^ right" run.log | cut -c1-1100
done
