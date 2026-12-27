#!/usr/bin/env bash
set -euo pipefail

core=ipc::control::tests::account_plan::dispatch_wake
logs=artifacts/ade-996

replace() {
  node --input-type=module - "$@" <<'NODE'
import { readFileSync, writeFileSync } from "node:fs";

const [, , file, oldText, newText] = process.argv;
const source = readFileSync(file, "utf8");
if (source.split(oldText).length !== 2) {
  throw new Error("Control must find exactly one occurrence in " + file);
}
writeFileSync(file, source.replace(oldText, newText));
NODE
}

expect_red() {
  local label="$1" case="$2" assertion="$3" log="$logs/$1.log"
  if cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
      "$case" -- --exact --show-output > "$log" 2>&1; then
    tail -n 55 "$log"
    echo "The $label control passed"
    exit 1
  fi
  tail -n 55 "$log"
  grep -aF "test $case ... FAILED" "$log"
  grep -aF "$assertion" "$log"
  grep -aE '^test result: FAILED\. 0 passed; 1 failed;' "$log"
}

accounts=crates/ade-core/src/store/accounts.rs
standing=crates/ade-core/src/agents/standing.rs
waits=crates/ade-core/src/agents/waits.rs
store=crates/ade-core/src/store/claude.rs
roles=crates/ade-core/src/pty/lifecycle/roles.rs
cadence=crates/ade-core/src/pty/standing/without_reset.rs

restore() {
  git restore -- "$accounts" "$standing" "$waits" "$store" "$roles" "$cadence"
}
trap restore EXIT

replace "$accounts" 'current > incoming && current <= at' 'current > incoming && current <= at && false'
replace "$standing" 'evidence_at.is_some_and(|at| at > since)' 'evidence_at.is_some_and(|at| at >= 0 && since >= 0)'
expect_red late-answer "$core::codex_resume_at_its_limit_with_a_late_account_answer" \
  'Codex must receive no first prompt at its limit'
grep -aF 'ADE996 forced order' "$logs/late-answer.log"
grep -aF 'left: Some("You have 1 unread message. Read it: ade mail inbox.' "$logs/late-answer.log"
restore

replace "$store" '(keeps_undated && !room).then_some(limit)' '(keeps_undated && !room && false).then_some(limit)'
expect_red undated-carry "$core::codex_keeps_mail_unread_at_an_undated_stop_until_a_new_answer_shows_room" \
  'the undated stop keeps the first mail prompt queued'
restore

replace "$roles" 'released_undated_resume = record.keeps_undated_limit();' 'released_undated_resume = false;'
expect_red readerless-press "$core::a_person_resumes_readerless_claude_with_its_queued_letter" \
  "a person's start releases the letter when the account cannot be asked"
restore

replace "$cadence" 'reader.then(|| at.saturating_add(LONG_WAIT))' 'reader.then_some(at)'
expect_red half-hour "$core::an_undated_codex_account_is_asked_once_per_half_hour_across_a_restart" \
  'the next half-hour claim survives the restart'
restore

replace "$roles" 'service.read_limits_after_stop(&account.account_id, since)' 'service.read_limits_for_start(&account.account_id)'
expect_red ask-at-press "$core::a_manual_codex_resume_asks_for_room_at_the_press" \
  'the answer asked at the press releases the queued letter'

restore

replace "$standing" '.or_else(|| used_up_reset(reading).filter(|reset| *reset > at))' ''
expect_red full-answer-date "$core::a_manual_codex_resume_starts_without_mail_if_the_reply_is_full" \
  'the full answer keeps its reset date'
restore

replace "$waits" 'if moves.running
        || wait
            .as_ref()
            .is_some_and(|wait| wait.reason != WaitReason::Limit)' 'if matches!(
        &wait,
        Some(Waits {
            reason: WaitReason::Permission | WaitReason::Question | WaitReason::HooksQuestion,
            ..
        })
    ) || moves.running'
expect_red blocked-move-priority "$core::a_blocked_move_is_shown_and_notified_before_and_after_undated_handoff" \
  'the blocked move must be shown immediately'
expect_red unconfirmed-start-priority "$core::an_unconfirmed_resume_stays_visible_while_an_undated_limit_holds" \
  'the unconfirmed start must stay visible while letters wait'
