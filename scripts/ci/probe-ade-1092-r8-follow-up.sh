#!/usr/bin/env bash
set -euo pipefail

args=()
failure=
case "$SUITE" in
  role-tab|start-account)
    file=$SUITE
    args=(--shard="$SHARD")
    ;;
  gestures)
    file=start-account
    args=(--grep 'ADE-1092 (changing card width during Start|blur during Start|a visible new cost cannot start|stopped Start accepts|a plan cost change during the press|Antigravity Resume keeps its own warning|r6 Antigravity confirmation handles a pending payer)')
    ;;
  wording-control)
    file=start-account
    args=(--grep 'ADE-1092 changing card width during Start with wording only')
    count=2
    failure='Error: The wide cost wording is visible before releasing Start'
    ;;
  mounts|mount-control)
    cat > ui/playwright.ade-1092-probe.config.ts <<'TS'
import config from "./playwright.config";

export default {
  ...config,
  projects: config.projects?.map(({ grepInvert, ...project }) =>
    project.name === "webkit" ? project : { ...project, grepInvert },
  ),
};
TS
    export ADE_PLAYWRIGHT_CONFIG=ui/playwright.ade-1092-probe.config.ts
    file=start-press-terms
    args=(--grep 'Start refuses a pointer click without its own down')
    count=4
    if [[ $SUITE == mount-control ]]; then
      failure='Error: changed terms were accepted'
    fi
    ;;
  *) exit 2 ;;
esac

if bash scripts/browser-e2e.sh "ui/e2e/$file.spec.ts" --project="$ENGINE" \
    "${args[@]}" --workers=2 --retries=0 --reporter=list 2>&1 | tee browser.log; then
  [[ -z $failure ]] || { echo "The control unexpectedly passed"; exit 1; }
  grep -Eq "^[[:space:]]*${count:-[1-9][0-9]*} passed" browser.log
else
  [[ -n $failure ]] || exit 1
  grep -Eq "^[[:space:]]*$count failed" browser.log
  [[ $(grep -Fc "$failure" browser.log) == "$count" ]]
fi
