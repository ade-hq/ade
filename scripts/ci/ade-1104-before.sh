#!/usr/bin/env bash
set -euo pipefail

mkdir -p proof-logs
shared=ipc::control::tests::account_plan::shared_codex_home
changed=$shared::a_waiting_codex_replacement_keeps_the_agent_when_its_payer_changes
unchanged=$shared::a_waiting_codex_replacement_starts_once_when_its_payer_is_unchanged
failed=0
status=0
cargo test --locked -p ade-core --features sandbox --lib -- "$changed" --exact --nocapture 2>&1 |
  tee proof-logs/changed.log || status=$?
if [[ "$status" != 101 ]] ||
  ! grep -Fq "test $changed ... FAILED" proof-logs/changed.log ||
  ! grep -Fq 'test result: FAILED. 0 passed; 1 failed;' proof-logs/changed.log ||
  ! grep -Fq 'shared_codex_home.rs:' proof-logs/changed.log ||
  ! grep -Fq 'left: Null' proof-logs/changed.log ||
  ! grep -Fq 'right: "conflict"' proof-logs/changed.log; then
  failed=1
fi
cargo test --locked -p ade-core --features sandbox --lib -- "$unchanged" --exact --nocapture 2>&1 |
  tee proof-logs/unchanged.log || failed=1
if ! grep -Fq "test $unchanged ... ok" proof-logs/unchanged.log ||
  ! grep -Fq 'test result: ok. 1 passed; 0 failed;' proof-logs/unchanged.log; then
  failed=1
fi
exit "$failed"
