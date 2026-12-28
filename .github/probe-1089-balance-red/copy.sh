#!/usr/bin/env bash
set -euo pipefail

logs=$1
mkdir -p "$logs"
failed=0
require_red() {
  local file=$1 title=$2 expected=$3 log status=0
  log="$logs/$title.log"
  bash scripts/browser-e2e.sh "$file" --project=chromium --workers 1 --reporter=list \
    --grep "$title$" >"$log" 2>&1 || status=$?
  cat "$log"
  if [[ $status == 1 ]] && grep -Fq 'Running 1 test' "$log" &&
    grep -Fq '1 failed' "$log" && grep -Fq "$title" "$log" && grep -Fq "$expected" "$log"; then
    printf 'result %s intended red\n' "$title"
  else
    printf 'result %s missed the intended assertion\n' "$title"
    failed=1
  fi
}

for language in ru en; do
  for reason in 'Codex exhausted funds' 'Codex key spending limit' 'Codex project spending limit' \
    'Codex organization spending limit' 'Claude exhausted funds'; do
    require_red roster-start.spec.ts "$reason has its own billing words in $language" \
      'header.getByText(words[language], { exact: true })'
  done
  require_red roster-start.spec.ts "only an undated Claude 429 on a linked key gets the spending hint in $language" \
    'await expect(limit).toContainText(note)'
done
for reason in balance spend_limit; do
  require_red waiting.spec.ts "two Codex agents share one $reason account row" 'Expected: 1'
done
exit "$failed"
