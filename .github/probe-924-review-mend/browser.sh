#!/usr/bin/env bash
set -euo pipefail

arm=$1
engine=$2
title='the Overview names a question ahead of an older rejected-key wait'
log=$(mktemp)
status=0
bash scripts/browser-e2e.sh waiting.spec.ts --project="$engine" --workers 1 --reporter=list \
  --grep "$title$" >"$log" 2>&1 || status=$?
cat "$log"
grep -F 'Running 1 test' "$log"
grep -F "$title" "$log"
if [[ $arm == red ]]; then
  test "$status" -eq 1
  grep -F '1 failed' "$log"
  test "$(grep -Fc 'Expected substring: "ждёт ответа"' "$log")" -eq 2
  if grep -Fq 'element(s) not found' "$log"; then exit 1; fi
else
  test "$status" -eq 0
  grep -F '1 passed' "$log"
fi
