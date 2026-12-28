#!/usr/bin/env bash
set -euo pipefail

arm=$1
engine=$2
browser=(bash scripts/browser-e2e.sh)
if [[ $arm == head ]]; then
  log=$(mktemp)
  "${browser[@]}" notice-press.spec.ts waiting.spec.ts roster-start.spec.ts account-key-locked.spec.ts \
    --project="$engine" --workers 2 --reporter=list 2>&1 | tee "$log"
  for name in \
    'a rejected-key notice opens and focuses the account key with settings closed' \
    'a rejected-key notice opens and focuses the account key with settings open' \
    'the tab lets the person answer a question while the linked key is refused' \
    'the Overview names a question ahead of an older rejected-key wait' \
    'a lost tab keeps its lost label beside the linked-key refusal'; do
    grep -F "$name" "$log"
  done
  exit 0
fi

bad=0
run_case() {
  local file=$1 name=$2 expected=$3 log status=0
  log=$(mktemp)
  "${browser[@]}" "$file" --project="$engine" --workers 1 --reporter=list \
    --grep "${name}$" >"$log" 2>&1 || status=$?
  cat "$log"
  if [[ $status -ne 1 ]] || ! grep -Fq 'Running 1 test' "$log" ||
    ! grep -Fq '1 failed' "$log" || ! grep -Fq "$name" "$log" ||
    ! grep -Fq "$expected" "$log"; then
    printf 'Did not fail at the intended assertion: %s\n' "$name"
    bad=1
  fi
}

for state in closed open; do
  run_case notice-press.spec.ts \
    "a rejected-key notice opens and focuses the account key with settings $state" \
    'toHaveAttribute("aria-expanded", "true")'
done
run_case waiting.spec.ts 'the tab lets the person answer a question while the linked key is refused' \
  'Expected: "Ждёт подтверждения"'
run_case waiting.spec.ts 'the Overview names a question ahead of an older rejected-key wait' \
  'Expected substring: "ждёт ответа"'
run_case roster-start.spec.ts 'a lost tab keeps its lost label beside the linked-key refusal' \
  'Expected: "Связь потеряна"'
exit "$bad"
