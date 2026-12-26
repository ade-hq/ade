#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
mkdir -p "$report"
git rev-parse HEAD^ > "$report/candidate.txt"
if [[ $1 == core ]]; then
  cargo test --locked -p ade-core --features sandbox --lib codex_launch_confirms_on -- --nocapture 2>&1 |
    tee "$report/core-before.log" && exit 1
  grep -F '2 failed' "$report/core-before.log"
  grep -F 'codex_launch_confirms_on_its_own_turn_start_before_the_first_answer ... FAILED' "$report/core-before.log"
  grep -F 'codex_launch_confirms_on_counted_usage_but_a_resume_cannot_use_old_tokens ... FAILED' "$report/core-before.log"
  grep -F 'right: "brief_running"' "$report/core-before.log"
else
  bun run build
  bun run e2e:browser --project=chromium --workers=1 --retries=0 \
    --reporter=list ui/e2e/launch-notice.spec.ts 2>&1 |
    tee "$report/browser-before.log" && exit 1
  grep -Eq '^[[:space:]]+2 failed' "$report/browser-before.log"
  find artifacts/browser -name error-context.md -exec cp --parents {} "$report/" \;
fi
