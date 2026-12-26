#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=c0d04e7b3f704115fd7b09454409eda79c5665bf
before=a191fc1a6eab4b9b5b3be1c50fa525c2329ec99a
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e ui/e2e-phone crates
git rev-parse "$candidate" > "$report/candidate.txt"

sources=(
  ui/src/core/UnreadMail.tsx
  ui/src/data/core-source.ts
  ui/src/data/projects-source.ts
  ui/src/waiting/unread.ts
)
trap 'git restore --source=HEAD -- "${sources[@]}"' EXIT

cases() {
  bun run e2e:browser --project=chromium --workers=1 --retries=0 --reporter=list \
    ui/e2e/unread-audience.spec.ts --grep 'ADE-930 (the roster fallback keeps queued mail|a (single agent|team role) without role control)' \
    2>&1 | tee "$report/$1.log"
}

bun run build
cases chromium
grep -Eq '^[[:space:]]+3 passed' "$report/chromium.log"

git restore --source="$before" -- "${sources[@]}"
bun run build
if cases chromium-before; then
  exit 1
fi
grep -Eq '^[[:space:]]+3 failed' "$report/chromium-before.log"
test "$(grep -Fc 'toHaveText(expected) failed' "$report/chromium-before.log")" -eq 3
