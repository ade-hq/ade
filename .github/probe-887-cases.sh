#!/usr/bin/env bash
set -euo pipefail

marker=.github/ade-887-removal
trap 'rm -f "$marker"' EXIT
mkdir -p artifacts/review
: > "$marker"

node scripts/check-browser-cases.mjs 0d84f89ad1ece93874e02bd365cca79aacded5ca HEAD |
  tee artifacts/review/browser-cases.md

browser() {
  bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0 \
    --reporter=list ui/e2e/roster-start.spec.ts "$@"
}

echo "::group::Run the whole roster file with every rule active"
intact=0
browser 2>&1 | tee artifacts/review/intact.log || intact=$?
if [[ -d artifacts/browser ]]; then
  cp -a artifacts/browser artifacts/review/intact
fi
echo "::endgroup::"
if (( intact != 0 )); then
  exit "$intact"
fi

red() {
  local rule=$1 title=$2 count=$3 message=$4
  local log="artifacts/review/$rule.log"
  local status=0
  echo "::group::Remove $rule"
  printf '%s\n' "$rule" > "$marker"
  browser --grep "$title" 2>&1 | tee "$log" || status=$?
  if (( status != 1 )) ||
    ! grep -Eq "^[[:space:]]+$count failed" "$log" ||
    [[ $(grep -Fc "Error: $message" "$log") != "$count" ]]; then
    echo "Expected $count failed case(s) for $rule with the specified assertion"
    echo "::endgroup::"
    return 1
  fi
  echo "Proved $rule with $count failed case(s)"
  echo "::endgroup::"
}

status=0
if [[ "$PLAYWRIGHT_PROJECT" == chromium ]]; then
  red running-progress 'a change to a running agent still describes' 1 \
    'a running agent keeps the session-change progress words' || status=1
else
  red stopped-progress 'the stopped row and tab show one start progress' 1 \
    'stopped Start says that the agent is starting' || status=1
  red busy-copy 'the stopped row and tab show one start progress' 1 \
    'the busy reason is available without duplicating visible progress' || status=1
  red refusal-hint 'the start hint yields to its refusal' 1 \
    'the row hides the start hint beside its refusal' || status=1
  red table-divider 'the stopped row keeps its long name.*1440px' 1 \
    'the live table divider ends at the row edge' || status=1
fi
exit "$status"
