#!/usr/bin/env bash
set -euo pipefail

phase=$1
cargo_args=(--locked -p ade-core --features sandbox)
paths=(crates/ade-core/src/pty/lifecycle/roles.rs crates/ade-core/src/pty/lifecycle/managed_plan/route.rs)

case "$ARM" in
  candidate) ;;
  before-card|before-rollout-preview)
    git fetch --depth=1 origin "$BASE"
    git restore --source="$BASE" -- "${paths[@]}"
    git diff --exit-code "$BASE" -- "${paths[@]}"
    ;;
  *) exit 64 ;;
esac

if [[ "$phase" == compile ]]; then
  cargo clippy "${cargo_args[@]}" --tests -- -D warnings
  exit
fi

mkdir -p proof-logs
failed=0
shared=ipc::control::tests::account_plan::shared_codex_home
draft=ipc::control::tests::account_plan::dispatch_wake::the_codex_preview_omits_the_payer_for_a_pending_session_with_a_draft
restored=$shared::a_managed_codex_limit_offer_names_the_payer_after_its_rollout_returns
missing=$shared::the_codex_preview_names_an_unknown_payer_when_the_agents_directory_is_gone

run() {
  local name=$1 expected=${2:-} log="proof-logs/${1##*::}.log" status=0
  echo "=== $name ==="
  cargo test "${cargo_args[@]}" --lib -- "$name" --exact --nocapture 2>&1 | tee "$log" || status=$?
  if [[ -z "$expected" ]]; then
    if [[ "$status" != 0 ]] ||
      ! grep -Fq "test $name ... ok" "$log" ||
      ! grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
      failed=1
    fi
  elif [[ "$status" != 101 ]] ||
    ! grep -Fq "test $name ... FAILED" "$log" ||
    ! grep -Fq 'test result: FAILED. 0 passed; 1 failed;' "$log" ||
    ! grep -Fq 'shared_codex_home.rs:' "$log" ||
    ! grep -Fq "$expected" "$log"; then
    failed=1
  fi
}

case "$ARM" in
  candidate)
    run "$restored"
    run "$missing"
    run "$draft"
    run "$shared::the_codex_preview_keeps_quiet_before_a_fresh_session_is_verified"
    for road in pristine adopted; do
      run "$shared::the_${road}_codex_preview_and_offer_name_the_same_foreign_payer"
      run "$shared::the_${road}_codex_preview_and_offer_omit_the_verified_subscription_payer"
      run "$shared::the_${road}_codex_preview_and_offer_report_an_unreadable_payer"
    done
    ;;
  before-card)
    run "$restored" 'full-limit offer must name the restored conversation'
    run "$missing" 'a missing working directory must leave the payer unknown'
    for road in pristine adopted; do
      run "$shared::the_${road}_codex_preview_and_offer_name_the_same_foreign_payer" 'the line before Resume and the limit offer must name the same payer'
      run "$shared::the_${road}_codex_preview_and_offer_report_an_unreadable_payer" 'the line before Resume and the limit offer must name the same payer'
    done
    ;;
  before-rollout-preview)
    run "$restored" 'the preview must name the same payer for the restored rollout'
    ;;
esac
exit "$failed"
