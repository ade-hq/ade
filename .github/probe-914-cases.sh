#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=$(git rev-parse HEAD^)
base=$(git rev-parse "$candidate^")
frames_case=ui/e2e/new-project-account.spec.ts
import_case=ui/e2e/router-import.spec.ts
mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e ui/e2e-phone crates
printf '%s\n' "$candidate" | tee "$report/candidate.txt"
node scripts/check-browser-cases.mjs "$base" "$candidate" |
  tee "$report/browser-cases.md"

browser() {
  local engine=$1 selection=$2 log=$3 status=0
  shift 3
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list --grep "$selection" "$@" 2>&1 | tee "$report/$log.log" || status=$?
  if (( status != 0 )) && [[ -d artifacts/browser ]]; then
    mkdir -p "$report/failures/$log"
    find artifacts/browser -name error-context.md -exec cp --parents {} "$report/failures/$log/" \;
  fi
  return "$status"
}

trap 'git restore --source=HEAD -- ui/src "$frames_case"' EXIT
bun run build
checks=0
browser chromium ADE-914 chromium "$frames_case" "$import_case" || checks=1
grep -Eq '^[[:space:]]+5 passed' "$report/chromium.log" || checks=1

cat .github/probe-914-frames.ts >> "$frames_case"
browser webkit 'ADE-914 Russian frame' webkit "$frames_case" || checks=1
grep -Eq '^[[:space:]]+4 passed' "$report/webkit.log" || checks=1
if [[ -d artifacts/browser ]]; then
  find artifacts/browser -type f -name 'ade-914-ru-*.png' -exec cp {} "$report/frames/" \;
fi
for width in 390 800 1440; do
  test -s "$report/frames/ade-914-ru-$width-suggestion.png" || checks=1
  test -s "$report/frames/ade-914-ru-$width-saved.png" || checks=1
done
test -s "$report/frames/ade-914-ru-390-offer.png" || checks=1
test -s "$report/frames/ade-914-ru-390-offer-accepted.png" || checks=1

git restore --source=HEAD -- "$frames_case"
git restore --source="$base" -- ui/src
bun run build
if browser chromium ADE-914 chromium-before "$frames_case" "$import_case"; then
  checks=1
fi
grep -Eq '^[[:space:]]+5 failed' "$report/chromium-before.log" || checks=1
exit "$checks"
