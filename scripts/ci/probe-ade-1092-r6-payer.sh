#!/usr/bin/env bash
set -euo pipefail
browser() {
  ADE_BROWSER_NIGHT=1 bash scripts/browser-e2e.sh ui/e2e/start-account.spec.ts \
    --project="$ENGINE" --workers=2 --retries=0 --reporter=list --grep "$1"
}
if [[ "$SUITE" == controls ]]; then
  if browser 'ADE-1092 r6 single-agent Overview' 2>&1 | tee browser.log; then
    echo 'The baseline unexpectedly kept the single agent on Overview.'
    exit 1
  fi
  grep -Eq '^[[:space:]]*3 failed' browser.log
  test "$(grep -Fc 'Error: The palette must keep the single agent on Overview' browser.log)" = 3
else
  browser 'ADE-1092 r6 Antigravity confirmation|ADE-1092 r6 single-agent Overview' 2>&1 | tee browser.log
fi
