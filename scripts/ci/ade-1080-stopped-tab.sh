#!/usr/bin/env bash
set -euo pipefail

arm=$1
if [[ ${2:-} != cases ]]; then
  git diff --exit-code "$ADE_1080_PRODUCT" -- crates contracts ui
  if [[ "$arm" == control ]]; then
    git fetch --depth=1 origin "$ADE_1080_CONTROL"
    git restore --source="$ADE_1080_CONTROL" -- \
      crates/ade-core/src/pty/lifecycle/moves.rs crates/ade-core/src/events/mod.rs
  fi
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

mkdir -p probe-logs
cargo_args=(--locked -p ade-core --features test-loopback,sandbox)
case_name=the_limit_tab_answers_once_when_the_move_finds_no_account
result=0

if [[ "$RUNNER_OS" == Linux ]]; then
  for round in {1..10}; do
    log="probe-logs/round-$round.log"
    printf '\n%s, round %s of 10\n' "$arm" "$round"
    if cargo test "${cargo_args[@]}" --lib -- "$case_name" --nocapture 2>&1 | tee "$log"; then
      if [[ "$arm" == control ]]; then
        printf 'Control stayed green for %s\n' "$case_name"
        result=1
      fi
    elif [[ "$arm" == candidate ]]; then
      result=1
    fi
    if [[ "$arm" == control ]]; then
      grep -F "$case_name' " "$log" | grep -F 'panicked at crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs:' || result=1
      grep -F 'the move starts unanswered and sends one manual-start answer when it gives up' "$log" || result=1
      grep -F 'left: [Null, Null, Bool(false)]' "$log" || result=1
      grep -F 'right: [Null, Bool(false)]' "$log" || result=1
    else
      grep -F "$case_name ... ok" "$log" || result=1
    fi
  done
fi

if [[ "$arm" == candidate ]]; then
  for group in \
    displayed_move_tests \
    antigravity_refusals_explain_the_skip_without_changing_its_wait \
    a_limit_move_leaves_out_antigravity_with_credits_on \
    an_antigravity_candidate_keeps_its_exact_billing_refusal_without_a_wait \
    a_stopped_tab_gets_the_move_explanation_without_an_assignment \
    a_stopped_limit_update_includes_a_new_explanation_with_the_same_answer \
    agents::introductions \
    notifications::tests::language; do
    log="probe-logs/${group//::/-}.log"
    cargo test "${cargo_args[@]}" --lib -- "$group" --nocapture 2>&1 | tee "$log" || result=1
    grep -Eq '^running [1-9][0-9]* tests?$' "$log" || result=1
  done
  log=probe-logs/legacy-key.log
  cargo test "${cargo_args[@]}" --test claude_adapter \
    -- automatic_move_records_every_skipped_claude_target_in_order --nocapture 2>&1 | tee "$log" || result=1
  grep -F 'automatic_move_records_every_skipped_claude_target_in_order ... ok' "$log" || result=1
fi
exit "$result"
