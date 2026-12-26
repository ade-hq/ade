#!/usr/bin/env bash
set -euo pipefail
marker=.github/ade-887-removal
trap 'rm -f "$marker"' EXIT
mkdir -p artifacts/review
case "$FRAME_SOURCE" in
  main)
    printf '%s\n' capture-main > "$marker"
    pattern='the stopped row keeps its long name.*1440px'
    ;;
  candidate)
    : > "$marker"
    pattern='the stopped row keeps its long name'
    ;;
esac
status=0
bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0 \
  --reporter=list ui/e2e/roster-start.spec.ts --grep "$pattern" \
  2>&1 | tee artifacts/review/frames.log || status=$?
if [[ -d artifacts/browser ]]; then
  cp -a artifacts/browser artifacts/review/frames
fi
exit "$status"
