#!/usr/bin/env bash
set -euo pipefail

engine=$1
report=artifacts/review
candidate=15a778e54325bb1fa4463b6ee374717d151a29de
before=0417fc6d32d5c52c2ac93cb098bf2be2638195d5
cases=ui/e2e/unread-audience.spec.ts
names='ADE-930 (a worker has no mark|an idle lead gets only|a single agent keeps its queued-mail mark while)'
sources=(ui/src/data/core-source.ts ui/src/waiting/unread.ts)
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e ui/e2e-phone crates
git rev-parse "$candidate" > "$report/candidate.txt"
trap 'git restore --source=HEAD -- "$cases" "${sources[@]}"' EXIT

if [[ "$engine" == webkit ]]; then
  # The product keeps these cases in Chromium. Run the same cases here in WebKit.
  sed -i -E "/$names/{n;s/\"@chromium\", //;}" "$cases"
fi

run_cases() {
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list "$cases" --grep "$names" 2>&1 | tee "$report/$1.log"
}

bun run build
run_cases fixed
grep -Eq '^[[:space:]]+3 passed' "$report/fixed.log"

git restore --source="$before" -- "${sources[@]}"
bun run build
if run_cases before; then
  exit 1
fi
grep -Eq '^[[:space:]]+2 failed' "$report/before.log"
grep -Eq '^[[:space:]]+1 passed' "$report/before.log"
grep -Fq 'Error: worker mark while the role list is held' "$report/before.log"
grep -Fq 'Error: lead mark while the role list is held' "$report/before.log"
test "$(grep -Fc 'toHaveCount(expected) failed' "$report/before.log")" -eq 2
grep -Eq '✓.*ADE-930 a single agent keeps its queued-mail mark while' "$report/before.log"
