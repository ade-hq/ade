#!/usr/bin/env bash
set -euo pipefail

node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build
args=(--locked -p ade-core --features test-loopback,sandbox)
if [[ $1 == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

[[ $1 == cases ]]
out=artifacts/ade-996-handoff
mkdir -p "$out"
failed=0
for name in \
  an_undated_codex_account_is_asked_once_per_half_hour_across_a_restart \
  codex_keeps_mail_unread_at_an_undated_stop_until_a_new_answer_shows_room \
  sending_a_terminal_line_at_an_undated_limit_asks_for_room \
  claude_without_a_quota_reader_offers_a_personal_resume_with_mail \
  a_blocked_move_is_shown_and_notified_before_and_after_undated_handoff \
  an_unconfirmed_resume_stays_visible_while_an_undated_limit_holds \
  stop_before_the_first_undated_handoff_clears_its_wait \
  stop_after_an_undated_handoff_removes_the_wait_immediately \
  stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff \
  resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff \
  a_pm_at_an_undated_limit_is_told_once_and_its_row_goes_when_it_goes_on \
  a_lead_under_a_pm_shows_its_undated_limit_and_tells_the_person_at_once \
  a_pm_and_a_lead_at_an_undated_limit_share_one_notice_and_keep_two_waits \
  an_ordinary_developer_at_an_undated_limit_waits_for_the_account_handoff \
  an_undated_account_notice_counts_only_the_two_developers_after_telling_the_pm \
  a_single_agent_already_told_of_its_undated_limit_needs_no_account_notice \
  a_dialogue_worker_under_a_pm_tells_the_person_at_its_undated_limit \
  sending_a_dialogue_message_at_an_undated_limit_asks_for_room
do
  log="$out/$name.log"
  cargo test "${args[@]}" --lib "$name" -- --nocapture 2>&1 | tee "$log" || failed=1
  grep -Fq 'test result: ok. 1 passed; 0 failed' "$log" || failed=1
done
exit "$failed"
