#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=fd9f4b11bb719893dd00de97dcff0b2fb1e336e1
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- crates
git rev-parse "$candidate" > "$report/candidate.txt"

check() {
  cargo test --locked -p ade-core --features sandbox --lib \
    'stop_reasons::unread::' -- --nocapture 2>&1 | tee "$report/$1.log"
}

check core-after
grep -Fq '5 passed; 0 failed' "$report/core-after.log"

waits=crates/ade-core/src/agents/waits.rs
mail=crates/ade-core/src/tasks/mail.rs
notice=crates/ade-core/src/pty/unread.rs
trap 'git restore --source=HEAD -- "$waits" "$mail" "$notice"' EXIT
# Put the mode notice back among the letters that start the idle wait.
sed -i '/letters.retain(|letter| !strictness_letter(letter));/d' "$waits"
# Clear the dispatcher and PM delivery while keeping the wait itself. Switch
# off the person fallback for a free worker with no PM.
sed -i 's/Ok(()) => mail::flush(service, store),/Ok(()) => (),/' "$notice"
sed -i 's/store.save_claude_with_unread_notice(terminal, \&adapter, \&notice)/store.save_claude(terminal, \&adapter)/' "$notice"
sed -i 's/None => UnreadRecipient::Owner,/None => UnreadRecipient::Nobody,/' "$mail"

if check core-regressions; then
  exit 1
fi
grep -Fq '1 passed; 4 failed' "$report/core-regressions.log"
for case in unread_worker_mail_tells_the_dispatcher_once_after_five_minutes \
  unread_free_reviewer_mail_goes_to_the_pm_with_no_task \
  unread_free_worker_mail_without_a_pm_waits_for_the_person \
  the_mode_notice_does_not_make_a_free_worker_wait_for_somebody; do
  grep -Eq "test .*::unread::${case} \.\.\. FAILED" "$report/core-regressions.log"
done
