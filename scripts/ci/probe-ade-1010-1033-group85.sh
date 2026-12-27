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
log=$(mktemp)
trap 'rm -f "$log"' EXIT

run_cases() {
  local module=$1 case_name full_name status
  shift
  for case_name in "$@"; do
    full_name="$prefix::$module::$case_name"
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

case "$group" in
  1010)
    run_cases choice \
      an_implicit_move_cannot_use_full_consent_from_a_resume \
      a_full_handover_target_without_a_plan_is_refused_before_the_stop \
      the_plan_names_the_by_hand_account_instead_of_offering_a_full_one \
      an_unnamed_all_accounts_start_offers_no_full_account_beside_room \
      a_named_full_account_outside_the_plan_can_start_without_saving_a_choice \
      an_old_undated_qwen_limit_uses_the_persons_charge_terms \
      an_old_undated_unaskable_claude_limit_uses_the_persons_charge_terms \
      a_project_without_a_plan_offers_only_its_sole_eligible_full_account \
      confirming_a_full_reading_does_not_lift_the_ceiling_share_or_hold \
      two_full_unchecked_accounts_require_a_persons_choice \
      a_full_codex_subscription_without_a_plan_reports_possible_or_unknown_credits \
      an_unnamed_full_account_is_offered_beside_a_held_account \
      an_unnamed_full_account_is_offered_beside_a_signed_out_account \
      an_unnamed_full_account_is_offered_beside_a_project_share_refusal
    run_cases paid_sign_in \
      a_full_codex_offer_does_not_authorize_a_key_that_signed_in_afterward \
      a_claude_key_report_cannot_be_overridden_by_full_limit_consent \
      a_stale_full_codex_reading_is_checked_on_offer_and_on_confirmation \
      a_codex_probe_without_an_answer_reoffers_the_saved_full_reading
    run_cases dispatch_wake \
      codex_keeps_its_unread_task_at_its_own_limit_on_resume \
      codex_does_not_keep_mail_unread_for_a_limit_from_an_older_rollout_turn \
      a_persons_queued_dispatch_does_not_resume_after_codex_credits_turn_on
    ;;
  1000)
    run_cases standing::stopped_work::own_stops::announced_reset::vendor_window \
      share_falling_below_its_cap \
      a_new_prompt_does_not_make_a_stale_full_window_available \
      a_status_line_cannot_drop_the_full_week \
      a_full_answer_read_by_this_press_is_distinguished_from_the_saved_reading \
      a_full_window_without_a_reset_needs_a_finished_turn_to_show_room \
      only_the_owner_can_confirm_a_full_account_and_its_next_turn_can_report_room \
      a_confirmed_start_stops_if_its_finished_turn_reports_a_full_window \
      a_discarded_answer_throttles_the_next_question_without_changing_the_reading \
      restart_and_go_on_needs_both_warnings_on_a_full_subscription \
      changing_charge_terms_reoffers_the_same_full_reading \
      confirmed_resume_still_obeys_the_plan_and_role_choice \
      a_carried_session_is_offered_its_own_account_when_the_plan_has_no_room \
      a_restored_limit_without_a_plan_offers_confirmation \
      an_unnamed_or_plan_start_cannot_confirm_a_full_account \
      a_confirmation_cannot_move_a_session_or_pay_by_key \
      a_confirmed_agent_ignores_a_neighbouring_sessions_full_line \
      a_native_vendor_stop_keeps_its_time_after_the_generation_ends \
      a_question_started_before_a_vendor_stop_cannot_release_it \
      a_neighbours_repeat_cannot_discard_a_question_asked_after_the_stop \
      a_stale_full_reading_still_allows_a_confirmed_start_on_all_accounts \
      a_stale_full_reading_still_allows_a_confirmed_resume_on_all_accounts
    run_cases standing::stopped_work::orderly_stop::after_reset \
      resume_at_a_carried_limit_reports_an_enabled_automatic_restart \
      resume_before_reset_keeps_the_task_unread_and_the_agent_at_limit
    run_cases standing::went_on a_new_start_keeps_the_account_whose_limit_is_over_before_its_reset
    ;;
  1027)
    run_cases extra_usage::review \
      a_pressed_listed_plan_renews_a_no_before_starting \
      a_pressed_all_accounts_plan_renews_a_no_before_unchecked_fallback \
      a_pressed_listed_plan_refuses_when_the_latest_check_has_no_extra_charge_answer \
      a_pressed_listed_plan_reads_a_new_account_before_starting \
      a_pressed_listed_plan_reads_missing_charges_even_with_fresh_limits \
      a_silent_first_read_returns_the_listed_plan_refusal_after_one_budget \
      a_fresh_listed_account_goes_first_without_asking_the_stale_one \
      an_expired_yes_still_sends_the_person_to_the_money_decision \
      a_pressed_plan_starts_when_the_program_replaces_an_expired_yes_with_no \
      a_silent_refresh_uses_one_pressed_budget_and_a_late_yes_leaves_the_agent_running \
      two_stale_accounts_share_the_five_second_wait_of_one_press \
      a_silent_pressed_start_checks_the_ceiling_or_first_reading_without_a_second_wait
    run_cases standing::beside \
      a_pressed_resume_renews_expired_charge_evidence_on_its_own_account \
      a_beside_charge_answer_with_old_numbers_cannot_confirm_no_extra_charges \
      a_fresh_charge_answer_beside_a_newer_live_reading_keeps_the_live_numbers
    ;;
  85)
    run_cases paid_sign_in::aged_charge_summary \
      the_plan_counts_an_old_no_until_a_check_fails_but_still_asks_before_starting
    run_cases standing::stopped_work::no_account::charge_notice \
      a_codex_credit_read_changes_the_stopped_tabs_answer \
      a_claude_usage_read_changes_the_stopped_tabs_answer_even_when_its_numbers_are_superseded \
      a_claude_read_without_a_folder_turn_changes_the_stopped_tabs_answer
    run_cases standing::stopped_work::own_stops::announced_reset::unnamed_token \
      by_the_time_nobody_goes_on_where_no_settings_name_the_token
    ;;
  1033)
    run_cases unknown_limit \
      a_named_unknown_limit_asks_once_and_binds_the_consent_to_one_start \
      an_unknown_limit_offer_is_replaced_after_a_term_change_and_cannot_be_replayed \
      a_plan_offers_one_unknown_account_and_leaves_several_to_the_picker \
      an_unknown_vendor_limit_can_be_confirmed_for_a_resume_or_a_new_session \
      an_unknown_limit_offer_does_not_waive_a_ceiling_or_allow_an_agent_to_consent \
      a_core_restart_requires_another_unknown_limit_question
    ;;
  1027-recovery)
    run_cases paid_sign_in::unpressed::remembered a_recovery_on_another_account_goes_by_the_numbers_from_before_the_restart
    run_cases standing::beside an_unpressed_resume_goes_to_the_spare_after_the_last_payer_read_turns_on
    run_cases standing::limit_move \
      a_held_message_puts_an_agent_that_a_person_stopped_back_under_the_plan \
      the_next_agent_moves_by_the_proof_that_the_first_one_got
    run_cases standing::missing_package a_recovery_on_another_account_fetches_the_claude_that_is_not_there
    run_cases standing::restart a_window_used_up_again_is_read_once_after_its_reset_and_the_agent_goes_on
    run_cases standing::resumed \
      a_turn_that_the_client_begins_leaves_an_agent_where_its_person_stopped_it \
      the_plan_moves_an_agent_that_a_person_stopped_only_after_their_next_message
    run_cases standing::stopped_work::own_stops::announced_reset an_askable_spare_does_not_inherit_the_left_accounts_announced_reset
    ;;
  *)
    printf 'Unknown case group: %s\n' "$group" >&2
    exit 2
    ;;
esac

printf 'ADE-%s: %d passed, %d failed, %d did not run\n' "$group" "$passed" "$failed" "$missing"
test "$failed" = 0 && test "$missing" = 0 && test "$passed" -gt 0
