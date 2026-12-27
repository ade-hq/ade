#!/usr/bin/env bash
# Probe for who pays when a closed window is opened again (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(ok|FAILED)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -160; failed=1; fi
}
told() { grep -aE "^(ClaudeCode|Codex|the person's press)" run.log | cut -c1-900; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture; told ;;
older-lib)
  run --no-fail-fast --lib -- window_close brought_back return_dispatch orderly_stop announced_reset unseen_payer unpressed paid_sign_in recovery duty ;;
older-bins)
  run --no-fail-fast --tests -- window_close window restore role_tabs close recovery ;;
page)
  bunx vitest run --config ui/vite.config.ts src/data src/ipc src/core || failed=1 ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
