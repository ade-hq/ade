#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=a191fc1a6eab4b9b5b3be1c50fa525c2329ec99a
before=48e7f75d0f106d4871f504bf29780d5a8e9dab31
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- crates
git rev-parse "$candidate" > "$report/candidate.txt"

check() {
  local log=$1 test_name=$2
  shift 2
  cargo test --locked -p ade-core --features sandbox --lib "$test_name" \
    -- --nocapture "$@" 2>&1 | tee "$report/$log.log"
}


sources=(
  crates/ade-core/src/agents/turn_end.rs
  crates/ade-core/src/agents/waits.rs
  crates/ade-core/src/notifications/agent.rs
  crates/ade-core/src/pty/mod.rs
  crates/ade-core/src/pty/unread.rs
  crates/ade-core/src/tasks/mail.rs
  crates/ade-core/src/store/tasks/mail.rs
  crates/ade-core/src/ipc/control/tests/stop_reasons/unread.rs
)

metric_files=(
  crates/ade-core/Cargo.toml
  crates/ade-core/src/store/mod.rs
)
cleanup() {
  git restore --source=HEAD -- "${sources[@]}" "${metric_files[@]}"
}
trap cleanup EXIT

measure_status=0
python3 .github/probe-930-measure.py
check sqlite-after count_unread_store_reads_for_eight_standing_workers || measure_status=1
cleanup
git restore --source=96c8b05ff06571f94d027861d8a4623644a98c3c -- "${sources[@]}"
python3 .github/probe-930-measure.py
check sqlite-before count_unread_store_reads_for_eight_standing_workers || measure_status=1
cleanup

check core-after stop_reasons::unread::
grep -Fq '11 passed; 0 failed' "$report/core-after.log"
check single-agent the_set_agent_does_not_wait_for_a_letter
grep -Fq '1 passed; 0 failed' "$report/single-agent.log"

git restore --source="$before" -- "${sources[@]}"
git restore --source=96c8b05ff06571f94d027861d8a4623644a98c3c -- crates/ade-core/src/ipc/control/tests/stop_reasons/unread.rs
if check core-before stop_reasons::unread:: --skip telling_a_dispatcher_does_not_tell_the_person_if_it_stops; then
  exit 1
fi
grep -Fq '5 passed; 5 failed' "$report/core-before.log"
for case in unread_free_reviewer_started_by_a_lead_tells_the_live_pm \
  unread_free_worker_started_by_a_lead_tells_the_person_without_a_pm \
  unread_worker_mail_passes_a_stopped_dispatcher_to_the_live_pm \
  unread_worker_mail_passes_a_stopped_pm_to_the_person \
  unread_worker_mail_passes_a_gone_cli_dispatcher_to_the_person; do
  grep -Eq "test .*::unread::${case} \.\.\. FAILED" "$report/core-before.log"
done

git restore --source=HEAD -- "${sources[@]}"
# Keep the repaired routing. Switch only the notice deduplication back to one audience.
sed -i 's/sent, !for_person/sent, true/' crates/ade-core/src/pty/unread.rs
if check core-single-audience telling_a_dispatcher_does_not_tell_the_person_if_it_stops; then
  exit 1
fi
grep -Fq '0 passed; 1 failed' "$report/core-single-audience.log"
grep -Fq 'tells_person(&core, &worker, &wait, at + 5 * MINUTE)' "$report/core-single-audience.log"

test "$measure_status" = 0
for scenario in routed person-already-told; do
  previous=$(awk -v scenario="$scenario" '$1 == "ADE930_SQL_READS" && $2 == scenario { print $3 }' "$report/sqlite-before.log")
  current=$(awk -v scenario="$scenario" '$1 == "ADE930_SQL_READS" && $2 == scenario { print $3 }' "$report/sqlite-after.log")
  test "$current" -lt "$previous"
  printf '%s %s -> %s SQLite reads\n' "$scenario" "$previous" "$current"
done
