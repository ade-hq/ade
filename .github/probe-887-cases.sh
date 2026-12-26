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
echo "::group::Existing stopped-roster geometry"
bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0 \
  --reporter=list ui/e2e/stop-reasons.spec.ts --grep 'a stop that adehq made' \
  2>&1 | tee artifacts/review/stop-reasons.log || status=1
echo "::endgroup::"
printf '%s\n' mixed-capture > "$marker"
browser --grep 'a hand-started agent leaves room' \
  2>&1 | tee artifacts/review/mixed-capture.log || status=1
if [[ -d artifacts/browser ]]; then
  cp -a artifacts/browser artifacts/review/mixed-capture
fi
printf '%s\n' capture-widths > "$marker"
browser --grep 'the stopped row keeps its long name' \
  2>&1 | tee artifacts/review/extra-widths.log || status=1
if [[ -d artifacts/browser ]]; then
  cp -a artifacts/browser artifacts/review/extra-widths
fi
case "$PLAYWRIGHT_PROJECT" in
  chromium)
    red permission-close 'leaving Terminals closes the permission panel' 1 \
      'leaving Terminals closes the permission panel' || status=1
    red retry-by-plan 'a refused chosen account can retry by the plan' 1 \
      'the row offers to retry by the plan' || status=1
    red draft-isolation 'using the roster leaves a typed replacement draft' 1 \
      'the replacement draft survives a press in Agents' || status=1
    red account-reads 'open stopped rows read only one project plan' 1 \
      'the open roster reads one plan and no lists, shares or moves' || status=1
    red answer-origin 'a refusal appears in the roster only after a press in that row' 1 \
      'a tab refusal is never repeated under the row' || status=1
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
    red automatic-name 'the stopped row keeps its long name.*1440px' 1 \
      'the name, state and Start remain whole in the row' || status=1
    red mixed-name-room 'a hand-started agent leaves room.*1440px' 1 \
      'the name, state and Start remain whole in the row' || status=1
    if [[ -d artifacts/browser ]]; then
      cp -a artifacts/browser artifacts/review/mixed-name-room
    fi
    red focus-during-start 'keyboard Start returns focus to its row opener' 1 \
      "a pending Start stays in the row's keyboard order" || status=1
    red second-press 'keyboard Start returns focus to its row opener' 1 \
      'a pending roster start sends exactly one request' || status=1
    red mixed-grid 'a hand-started agent leaves room.*1440px' 1 \
      'the mixed table keeps its columns aligned above Start' || status=1
    red focus-return 'keyboard Start returns focus to its row opener' 1 \
      'keyboard Start leaves focus on its row opener' || status=1
    red wide-stack 'the stopped row keeps its long name.*1440px' 1 \
      'only the wide layout places Start alongside the opener' || status=1
    if [[ -d artifacts/browser ]]; then
      cp -a artifacts/browser artifacts/review/wide-stack
    fi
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
