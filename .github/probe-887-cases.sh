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
case "$PLAYWRIGHT_PROJECT" in
  chromium)
    red start-request 'a stopped agent starts from its roster row' 1 \
      'the row sends the start request' || status=1
    red row-refusal 'a refused start stays under its own row' 1 \
      'the refused start is answered in its row' || status=1
    red failed-try 'after the announced try failed' 1 \
      'the failed scheduled try leaves Start available' || status=1
    red lost-sign-in 'a lost sign-in answers at the row' 1 \
      'lost sign-in leaves Start available' || status=1
    red account-picker 'a lost sign-in answers at the row' 1 \
      'the account refusal action routes to the agent tab' || status=1
    red automatic-return 'automatic recovery keeps its announced time' 1 \
      'scheduled automatic recovery has no Start' || status=1
    red preview-budget 'the roster previews only each visible Start session' 1 \
      "the roster asks for only the visible actions' sessions" || status=1
    red tab-preview 'the roster previews only each visible Start session' 1 \
      'the tab still previews both launch sessions and the role' || status=1
    ;;
  webkit)
    red keyboard-arrow 'the named arrow and Start are separate' 1 \
      'the arrow is a separate keyboard stop' || status=1
    red button-column 'the stopped row keeps its long name' 3 \
      'the name, state and Start remain whole in the row' || status=1
    ;;
  *)
    echo "Unsupported browser project: $PLAYWRIGHT_PROJECT"
    exit 2
    ;;
esac
exit "$status"
