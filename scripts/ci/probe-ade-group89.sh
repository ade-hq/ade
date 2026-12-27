#!/usr/bin/env bash
set -euo pipefail

group=${1:?Choose verify or a case group}
if [[ "$group" == verify ]]; then
  git merge-base --is-ancestor "$DELIVERY" HEAD
  git diff --exit-code "$DELIVERY" HEAD -- crates ui docs contracts Cargo.toml Cargo.lock package.json bun.lock rust-toolchain.toml
  exit
fi

prefix=ipc::control::tests::account_plan
passed=0
failed=0
missing=0
log_dir=artifacts/group89
mkdir -p "$log_dir"

run_cases() {
  local module=$1 case_name full_name status log
  shift
  for case_name in "$@"; do
    full_name="$prefix::$module::$case_name"
    log="$log_dir/${module//::/-}--$case_name.log"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$full_name" -- --exact --nocapture >"$log" 2>&1 || status=$?

    cat "$log"
    if ! grep -Fxq 'running 1 test' "$log"; then
      printf 'NOT RUN %s (exit %s)\n' "$full_name" "$status"
      missing=$((missing + 1))
    elif [[ "$status" == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
      printf 'PASS %s\n' "$full_name"
      passed=$((passed + 1))
    else
      printf 'FAIL %s (exit %s)\n' "$full_name" "$status"
      failed=$((failed + 1))
    fi
  done
}

queued=a_persons_queued_dispatch_does_not_resume_after_codex_credits_turn_on

case "$group" in
  cases)
    run_cases choice \
      a_full_handover_target_without_a_plan_is_refused_before_the_stop \
      a_relaunch_naming_another_full_account_leaves_the_agent_running \
      an_implicit_move_cannot_use_full_consent_from_a_resume \
      confirming_resume_keeps_the_saved_choice_outside_the_plan
    run_cases holds a_hold_set_after_the_choice_makes_the_start_choose_again
    run_cases dispatch_wake "$queued" a_full_paid_claude_account_does_not_restart_for_the_owners_queued_task
    run_cases paid_sign_in \
      a_full_codex_offer_does_not_authorize_a_key_that_signed_in_afterward \
      a_stale_full_codex_reading_is_checked_on_offer_and_on_confirmation
    run_cases paid_sign_in::unpressed::one_after_another \
      a_start_does_not_wait_for_the_client_of_another_agents_account \
      a_choice_made_while_the_client_is_asked_is_the_one_that_pays \
      a_stop_while_the_client_is_asked_wins_over_the_start
    run_cases paid_sign_in::unpressed::downloads \
      a_start_in_the_terminal_beside_the_download_is_the_only_one \
      a_stop_during_the_download_wins_over_the_restart
    run_cases standing::stopped_work::own_stops::announced_reset::vendor_window \
      a_full_answer_read_by_this_press_is_distinguished_from_the_saved_reading \
      a_discarded_answer_throttles_the_next_question_without_changing_the_reading \
      changing_charge_terms_reoffers_the_same_full_reading \
      a_confirmation_cannot_move_a_session_or_pay_by_key
    run_cases unknown_limit \
      a_named_unknown_limit_asks_once_and_binds_the_consent_to_one_start \
      an_unknown_limit_offer_is_replaced_after_a_term_change_and_cannot_be_replayed \
      a_plan_offers_one_unknown_account_and_leaves_several_to_the_picker \
      changed_charge_terms_invalidate_the_unknown_offer_on_all_accounts
    run_cases extra_usage::review two_stale_accounts_share_the_five_second_wait_of_one_press
    if [[ "${RUNNER_OS:-}" == Linux ]]; then
      run_cases paid_sign_in::unpressed::asked_again a_new_session_that_only_a_stored_token_refuses_asks_the_client_once
      run_cases standing::charge_recovery::review the_first_repeat_reaches_the_program_after_the_default_reader_interval
      run_cases standing::restart::asked_before_the_line the_client_is_asked_who_pays_right_before_the_line
    fi
    printf 'Group 89: %d passed, %d failed, %d did not run\n' "$passed" "$failed" "$missing"
    test "$failed" = 0 && test "$missing" = 0 && test "$passed" -gt 0
    ;;
  queued-control)
    git diff --exit-code
    python - <<'PYTHON'
from pathlib import Path

source = Path("crates/ade-core/src/pty/lifecycle/roles.rs")
text = source.read_text(encoding="utf-8")
start = "                // The caller queued the dispatch before these billing terms were known.\n"
end = "                if gated\n                    && by_person\n                    && (gates.asked() || gates == Gates::StrictHandover)\n"
assert text.count(start) == text.count(end) == 1
index = text.index(start)
source.write_text(text[:index] + text[text.index(end, index):], encoding="utf-8", newline="\n")
PYTHON
    git diff --check
    log="$log_dir/queued-control.log"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
      "$prefix::dispatch_wake::$queued" -- --exact --nocapture >"$log" 2>&1 || status=$?
    cat "$log"
    test "$status" = 101
    grep -Fx 'running 1 test' "$log"
    grep -F 'left: String("admitted")' "$log"
    grep -F 'right: "refused"' "$log"
    ;;
  *)
    printf 'Unknown case group: %s\n' "$group" >&2
    exit 2
    ;;
esac
