#!/usr/bin/env bash
# Probe: what ends the client of one case (ADE-1004), on its own branch only. Marks only, no change of behaviour.
set -uo pipefail
python3 scripts/ci/probe-ade-1004-marks.py || exit 1
seen=0
for case in a_close_beside_a_silent_client_is_told_while_that_client_still_runs a_close_waits_only_for_the_process_beside_an_introduced_client; do
  echo "=== $case"
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- "$case" --nocapture > run.log 2>&1; echo "exit $?"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -80
  grep -aE "MARK|panicked at|^ *(left|right):|^waiting for|^test result|^at the stop" run.log | cut -c1-420 | head -200
  grep -aq "who still runs" run.log && seen=$((seen + 1))
done
((seen == 2))
