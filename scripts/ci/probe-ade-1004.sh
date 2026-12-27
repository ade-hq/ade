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
# tell <file> <the arm that throws the reason away>
tell() {
  python3 - "$1" "$2" <<'PY' || exit 1
import sys
name, old = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
new = old.replace("Err(_) => ", "Err(cause) => { eprintln!(\"REFUSED {} {cause:?}\", entry.title); ").rstrip(",") + " }"
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
told() { grep -aE "REFUSED" run.log | cut -c1-900; grep -aE "^(ClaudeCode|Codex|the person's press)" run.log | cut -c1-900; }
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
  bun x vitest run --config ui/vite.config.ts src/data src/ipc src/core || failed=1 ;;
why-base|why-mend)
  s=crates/ade-core/src
  if [ $PART = why-base ]; then
    git checkout -q 244c95d0a320639b6ea11ccbd14ca017f5e9b357 -- $s/pty/lifecycle/roles/window_close.rs $s/store/window_close.rs $s/supervisor || exit 1
  fi
  tell $s/supervisor/window_close.rs "Err(_) => RestoreOutcome::Unavailable,"
  git diff HEAD --stat -- crates | tail -8
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture --test-threads 2; told ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
