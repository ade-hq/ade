#!/usr/bin/env bash
# Probe for the line of held letters (ADE-1066), on its own branch only.
set -uo pipefail
failed=0
mkdir -p frames
plain() { sed -E 's/\x1b\[[0-9;]*m//g' run.log; }
browser() {
  bun run e2e:browser --retries=0 --reporter=list "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  plain | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -160
  return $status
}
if [ "$PART" = scenes ]; then
echo "=== UNIT"
CI=1 bun run test:ui ui/src > unit.log 2>&1; unit=$?
sed -E 's/\x1b\[[0-9;]*m//g' unit.log | grep -aE "FAIL|AssertionError|Tests|Test Files|expected" | head -60
((unit)) && failed=1
echo "=== THE FILES"
browser --project=webkit --project=chromium ui/e2e/payer-changed.spec.ts ui/e2e/letters-held.spec.ts || failed=1
find . -path ./node_modules -prune -o -path ./frames -prune -o -name 'silence-*.png' -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
echo "=== THE NEIGHBOURS"
browser --project=webkit --project=chromium ui/e2e/notice-press.spec.ts ui/e2e/waiting.spec.ts ui/e2e/payer-unknown.spec.ts || failed=1
ls frames
exit "$failed"
fi
# half <what> <file> <old> <new> <words of the failure> <at least> <which>: every case that falls falls on these words.
half() {
  python3 - "$2" "$3" "$4" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
  echo "=== HALF $1"; git diff -U0 -- ui/src | grep '^[-+@]'
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser --project=webkit --project=chromium ui/e2e/payer-changed.spec.ts -g "$7"
  local fell on
  fell=$(plain | sed -nE 's/^ +([0-9]+) failed.*/\1/p' | tail -1)
  # Words of a message stand in the error, and may stand in the quoted line too.
  on=$(plain | grep -E '^ +Error:' | grep -cF "$5")
  [ "$on" = 0 ] && on=$(plain | grep -E '^ +> +[0-9]+ [|]' | grep -cF "$5")
  echo "fell: ${fell:-0}, on the named words: $on"
  if [ "${fell:-0}" -ge "$6" ] && [ "$on" = "$fell" ]; then
    echo "HALF RED: ${fell} fell, all on the named words"
  else
    echo "HALF PROVES NOTHING"; failed=1
  fi
  git checkout -q HEAD -- ui/src
}
W=ui/src/waiting
half "silence and limit of one account share a row" $W/waiting.ts '`${awaited}:${account}`' '`account:${account}`' "one row for each account and reason" 4 "a silent client has one row"
half "the project says that the plan may not pay" $W/agent-wait.ts '  if (silentPayerWait(wait)) return heldLine(wait, terminal.agent?.client);' '' "the line of the tab, in the project" 4 "a silent client has one row"
half "the card says that the plan may not pay" ui/src/data/projects-source.ts '    return "payer_unanswered";' '    return "payer_changed";' "the short word of both projects" 4 "a silent client has one row"
exit "$failed"
