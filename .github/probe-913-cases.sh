#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=1eecffaede88ad4e74b0ee40225023a627bba3ea
case_file=ui/e2e/start-account.spec.ts
unit_file=ui/src/core/legacy-launch.test.ts
mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e crates docs/contracts
git rev-parse "$candidate" | tee "$report/candidate.txt"
node scripts/check-browser-cases.mjs 9ac19758f42000a42abf783b59ed8a2f7930ab1b HEAD |
  tee "$report/browser-cases.md"

browser() {
  local engine=$1 selection=$2 file=${3:-$case_file} status=0
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list --grep "$selection" "$file" || status=$?
  if (( status != 0 )) && [[ -d artifacts/browser ]]; then
    local failures="$report/failures/$engine-${selection//[^a-zA-Z0-9]/_}"
    mkdir -p "$failures"
    find artifacts/browser -name error-context.md -exec cp --parents {} "$failures/" \;
  fi
  return "$status"
}

bun run build
checks=0
bun run test:ui "$unit_file" 2>&1 | tee "$report/unit.log" || checks=1
browser chromium ADE-913 2>&1 | tee "$report/chromium.log" || checks=1
browser chromium ADE-913 ui/e2e/new-project.spec.ts \
  2>&1 | tee "$report/sign-in.log" || checks=1
browser webkit 'releasing Space from Sign in' ui/e2e/new-project.spec.ts \
  2>&1 | tee "$report/webkit-sign-in.log" || checks=1
browser webkit 'position during refresh' 2>&1 | tee "$report/webkit-refresh.log" || checks=1

trap 'git restore --source=HEAD -- ui/src "$case_file"' EXIT
sed -i '/^    projects_root: "\/projects",$/a\    sandbox: { worktree: { available: true } },' "$case_file"
sed -i '/^      case "terminal.list":/e cat .github/probe-913-terminal.inc' "$case_file"
cat .github/probe-913-frames.ts >> "$case_file"
status=0
browser webkit 'Legacy account frames' 2>&1 | tee "$report/webkit.log" || status=$?
if [[ -d artifacts/browser ]]; then
  find artifacts/browser -type f -name 'ade-913-ru-*.png' -exec cp {} "$report/frames/" \;
  if (( status != 0 )); then cp -a artifacts/browser "$report/webkit-failure"; fi
fi
if (( status != 0 )); then checks=1; fi
grep -Eq '^[[:space:]]+10 passed' "$report/webkit.log" || checks=1
for frame in 390-waiting 800-waiting 1440-waiting 390-checking 1440-tab 800-menu 1440-menu 390-replace 800-replace 390-refusal; do
  test -s "$report/frames/ade-913-ru-$frame.png" || checks=1
done

cp "$unit_file" "$RUNNER_TEMP/ade-913-legacy-launch.test.ts"
git restore --source=HEAD -- "$case_file"
git restore --source=accbe082c4a34b2817253697c509040f1ba92000 -- ui/src
cp "$RUNNER_TEMP/ade-913-legacy-launch.test.ts" "$unit_file"
bun run build
if bun run test:ui "$unit_file" -t 'refreshing a second role' 2>&1 | tee "$report/red-unit.log"; then checks=1; fi
grep -F 'refreshing a second role keeps the first role' "$report/red-unit.log" >/dev/null || checks=1
red_cases='account refresh explains|new paid default is being read|with or without a model can retry|failed account check offers Retry|live account update refreshes|through the palette carries'
if browser chromium "$red_cases" 2>&1 | tee "$report/red-chromium.log"; then checks=1; fi
grep -Eq '^[[:space:]]+6 failed' "$report/red-chromium.log" || checks=1

git restore --source=HEAD -- ui/src
git restore --source=cdb577e7180abeff47d21df3dc502472cd36b7ce -- ui/src
bun run build
if browser chromium 'changed Resume account|palette Resume session|palette Restart with a new session|palette Start for a waiting row' \
  2>&1 | tee "$report/red-review-r2.log"; then checks=1; fi
grep -Eq '^[[:space:]]+5 failed' "$report/red-review-r2.log" || checks=1
if browser webkit 'releasing Space from Sign in' ui/e2e/new-project.spec.ts \
  2>&1 | tee "$report/red-webkit-sign-in.log"; then checks=1; fi
grep -Eq '^[[:space:]]+1 failed' "$report/red-webkit-sign-in.log" || checks=1

git restore --source=HEAD -- ui/src
git restore --source=7a0bbe1dd6a8540865597cb635993d1d801ec077 -- ui/src/core/SavedRoleStart.tsx
bun run build
if browser chromium 'ADE-913 a .* press on Sign in' ui/e2e/new-project.spec.ts \
  2>&1 | tee "$report/red-sign-in-press.log"; then checks=1; fi
grep -Eq '^[[:space:]]+2 failed' "$report/red-sign-in-press.log" || checks=1
git restore --source=HEAD -- ui/src
git restore --source=638eff44964ec4171ed59ee3aad785ec890a81e0 -- ui/src/components/ProjectPage.tsx
bun run build
if browser chromium 'waiting-role palette keeps its direct request' \
  2>&1 | tee "$report/red-waiting-palette.log"; then checks=1; fi
grep -Eq '^[[:space:]]+1 failed' "$report/red-waiting-palette.log" || checks=1
exit "$checks"
