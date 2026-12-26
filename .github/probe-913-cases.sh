#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=accbe082c4a34b2817253697c509040f1ba92000
case_file=ui/e2e/start-account.spec.ts
mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e crates docs/contracts
git rev-parse "$candidate" | tee "$report/candidate.txt"
node scripts/check-browser-cases.mjs 9ac19758f42000a42abf783b59ed8a2f7930ab1b HEAD |
  tee "$report/browser-cases.md"

browser() {
  local engine=$1 selection=$2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0     --reporter=list --grep "$selection" "$case_file"
}

bun run build
browser chromium ADE-913 2>&1 | tee "$report/chromium.log"
grep -Eq '^[[:space:]]+[1-9][0-9]* passed' "$report/chromium.log"
browser webkit 'position during refresh' 2>&1 | tee "$report/webkit-refresh.log"
grep -Eq '^[[:space:]]+1 passed' "$report/webkit-refresh.log"

trap 'git restore --source=HEAD -- "$case_file"' EXIT
cat .github/probe-913-frames.ts >> "$case_file"
status=0
browser webkit 'Legacy account frames' 2>&1 | tee "$report/webkit.log" || status=$?
if [[ -d artifacts/browser ]]; then
  find artifacts/browser -type f -name 'ade-913-ru-*.png' -exec cp {} "$report/frames/" \;
  if (( status != 0 )); then cp -a artifacts/browser "$report/webkit-failure"; fi
fi
if (( status != 0 )); then exit "$status"; fi
grep -Eq '^[[:space:]]+9 passed' "$report/webkit.log"
for frame in 390-waiting 800-waiting 1440-waiting 390-tab 1440-tab 800-menu 1440-menu 390-replace 800-replace 390-refusal; do
  test -s "$report/frames/ade-913-ru-$frame.png"
done
