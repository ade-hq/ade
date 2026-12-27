#!/usr/bin/env bash
set -euo pipefail
gate=crates/ade-core/src/accounts/gate.rs
reports=crates/ade-core/src/pty/mod.rs
case_file=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset/vendor_window.rs
trap 'git restore -- "$gate" "$reports" "$case_file"' EXIT
selected() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$1" -- --show-output
}
expect_red() {
  local case=$1 failure=$2 result=0
  selected "$case" > "$case.log" 2>&1 || result=$?
  cat "$case.log"
  test "$result" != 0
  grep -F 'test result: FAILED. 0 passed; 1 failed;' "$case.log"
  grep -F "$failure" "$case.log"
}
python3 - "$gate" "$reports" <<'PY'
import sys
from pathlib import Path
gate = Path(sys.argv[1])
source = gate.read_text()
before = '== Some(confirmation.read_at)'
assert source.count(before) == 1
gate.write_text(source.replace(before, '== Some(confirmation.read_at.saturating_sub(1))'), newline='\n')
PY
expect_red only_the_owner_can_confirm_a_full_account_and_its_next_turn_can_report_room vendor_limit_reached
git restore -- "$gate"
python3 - "$reports" <<'PY'
import sys
from pathlib import Path
reports = Path(sys.argv[1])
source = reports.read_text()
before = '(&sample.rates, (sample.at, Some(*began_at)))'
assert source.count(before) == 1
reports.write_text(source.replace(before, '(&sample.rates, (sample.at, Some(*began_at).filter(|_| false)))'), newline='\n')
PY
expect_red only_the_owner_can_confirm_a_full_account_and_its_next_turn_can_report_room "waiting for the successful turn's matching rate line is saved"
git restore -- "$reports"
cat scripts/ci/ade-1000-question-time.rs >> "$case_file"
selected question_cost_before_accepting_a_saved_full_account 2>&1 | tee vendor-question-time.log
grep -F 'test result: ok. 1 passed;' vendor-question-time.log
grep -F 'ADE1000 positive quota question: questions=1 elapsed_ms=' vendor-question-time.log
