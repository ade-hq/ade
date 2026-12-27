#!/usr/bin/env bash
set -euo pipefail
plan=ipc::control::tests::account_plan::adopted_codex_recovery
cases=(
  a_refused_adopted_resume_hands_over_once_and_keeps_the_old_conversation
  a_refused_adopted_resume_tells_why_its_metered_successor_cannot_start
  a_failed_adopted_handover_leaves_no_taken_account_or_unexplained_wait
)
failed=0
for name in "${cases[@]}"; do
  cargo test --locked -p ade-core --features "$FEATURES" --lib "$plan::$name" -- --exact --nocapture || failed=1
done
exit "$failed"
