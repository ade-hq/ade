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
red automatic-name 'the stopped row keeps its long name.*1440px' 1 \
  'the automatic-return name fits without ellipsis' || status=1
if [[ -d artifacts/browser ]]; then
  cp -a artifacts/browser artifacts/review/automatic-name
fi
exit "$status"
