#!/usr/bin/env bash
set -euo pipefail

mode=${1:?compile or rounds}
node scripts/check-public.mjs
bash scripts/ci/hosted-setup.sh bun
bun install --frozen-lockfile
bun run build

case "$mode" in
  compile)
    cargo clippy --locked -p ade-core --features test-loopback,sandbox --tests -- -D warnings
    ;;
  rounds)
    export RUST_BACKTRACE=1
    case_name=ipc::control::tests::account_plan::standing::goes_on::a_dated_stop_keeps_its_wait_when_restart_sees_room_asked_before_the_stop
    log_dir=artifacts/ade-996-windows-folder
    mkdir -p "$log_dir"
    failed=0
    for round in {1..10}; do
      log="$log_dir/round-$round.log"
      status=0
      cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$case_name" -- --exact --show-output > "$log" 2>&1 || status=$?
      printf 'Round %s exited with %s\n' "$round" "$status"
      grep -aE "^running 1 test$|^test $case_name \.\.\.|folder (wait|lease|reader):|^test result:|panicked at|^error" "$log" || true
      if [[ "$status" != 0 ]] || ! grep -aFq "test $case_name ... ok" "$log" || ! grep -aEq '^test result: ok\. 1 passed; 0 failed;' "$log"; then
        failed=1
      fi
    done
    exit "$failed"
    ;;
  *)
    printf 'Unknown probe mode %s\n' "$mode" >&2
    exit 2
    ;;
esac
