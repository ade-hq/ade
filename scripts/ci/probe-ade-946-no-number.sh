#!/usr/bin/env bash
# Probe for ADE-967: an agent stopped at its limit, and a silent client in a folder of an organisation.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(FAILED|ok)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA16 "panicked at" run.log | head -150; failed=1; fi
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- in_a_folder_of_an_organisation what_decides_the_start_after_a_stop --nocapture
  echo "--- told"; grep -aE "^(a key |control, |the account: )" run.log
  run --no-fail-fast --lib -- account_plan::paid_sign_in:: ;;
esac
exit "$failed"
