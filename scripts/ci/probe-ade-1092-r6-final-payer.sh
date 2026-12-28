#!/usr/bin/env bash
set -euo pipefail

browser() {
  local file=$1
  shift
  bash scripts/browser-e2e.sh "ui/e2e/$file.spec.ts" --project="$ENGINE" \
    --shard="$SHARD" --workers=2 --retries=0 --reporter=list "$@"
}

# Apply the engine override only to named cross-engine checks. Playwright's
# CLI grep does not override a project's separate tag filter.
named_browser() {
  local config=ui/playwright.ade-1092-probe.config.ts
  cat > "$config" <<'TS'
import config from "./playwright.config";

export default {
  ...config,
  projects: config.projects?.map(({ grepInvert, ...project }) =>
    project.name === "webkit" ? project : { ...project, grepInvert },
  ),
};
TS
  ADE_PLAYWRIGHT_CONFIG="$config" browser "$@"
}

case "$SUITE" in
  controls)
    if browser start-account --grep 'ADE-1092 (r6|a desktop refusal stays below the stopped buttons at 1000px)' 2>&1 | tee browser.log; then
      echo "The ADE-1092 cases passed without their mends."
      exit 1
    fi
    grep -Eq '^[[:space:]]*14 failed' browser.log
    grep -Fq 'Error: The desktop refusal must not move the stopped buttons' browser.log
    grep -Fq "Error: A launch refusal cannot hide the menu's charge warning" browser.log
    grep -Fq 'Error: The palette cannot relaunch on a refused card without disclosure' browser.log
    test "$(grep -Fc 'Error: The palette must keep the single agent on Overview' browser.log)" = 3
    grep -Fq "Error: An abandoned New session cannot choose the next Start's session" browser.log
    grep -Fq 'Error: The next Resume keeps the account it resolved' browser.log
    test "$(grep -Fc 'Error: The running menu waits until the payer is known' browser.log)" = 4
    test "$(grep -Fc "Error: The Antigravity confirmation shows the payer answer or the bounded fallback" browser.log)" = 2
    ;;
  label-control)
    if browser start-account --grep 'ADE-1023 an unplanned palette restart waits until the account is known' 2>&1 | tee browser.log; then
      echo 'The old pending-account button name was found before the mend.'
      exit 1
    fi
    grep -Eq '^[[:space:]]*1 failed' browser.log
    grep -Fq 'expect(locator).toBeDisabled() failed' browser.log
    grep -Fq 'element(s) not found' browser.log
    ;;
  payer)
    browser start-account --grep 'ADE-1023 an unplanned palette restart waits until the account is known|ADE-1092 r6|ADE-1092 a late restart cost must stand|ADE-1092 a desktop refusal stays below the stopped buttons' 2>&1 | tee browser.log
    grep -Eq '^[[:space:]]*20 passed' browser.log
    ;;
  nightly-wait)
    ADE_BROWSER_NIGHT=true named_browser start-account --grep 'ADE-913 Start goes after five seconds when the legacy account lookup has no answer' 2>&1 | tee browser.log
    grep -Eq '^[[:space:]]*1 passed' browser.log
    ;;
  *)
    browser "$SUITE" 2>&1 | tee browser.log
    grep -Eq '^[[:space:]]*[1-9][0-9]* passed' browser.log
    ;;
esac
