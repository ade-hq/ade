#!/usr/bin/env bash
# Diagnosis for ADE-871, on its own branch only: what each wait, try and letter did.
set -uo pipefail

cargo test --locked -p ade-core --features sandbox --lib \
  room_wakes::earliest_reset:: -- --nocapture --test-threads=1 > run.log 2>&1
echo "=== exit $?"
grep -aE "^DIAG|^test |panicked at|^test result|^error" -A1 run.log
exit 0
