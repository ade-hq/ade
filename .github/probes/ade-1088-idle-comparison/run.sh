#!/usr/bin/env bash
set -euo pipefail

out=artifacts/ade-1088-idle-comparison
mkdir -p "$out"
case "$ADE_1088_IDLE_SCENE" in
  dated|together) ;;
  *) exit 2 ;;
esac

path=ipc::control::tests::account_plan::standing::goes_on::lost_prompt
name=matching_stop_ids_dated_limits_and_key_accounts_keep_their_existing_paths
code=0
cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
  "$path::$name" -- --exact --nocapture > "$out/scene.log" 2>&1 || code=$?
cat "$out/scene.log"
grep -q '^running 1 test$' "$out/scene.log"
grep -q 'ADE1088_IDLE_END' "$out/scene.log"
exit "$code"
