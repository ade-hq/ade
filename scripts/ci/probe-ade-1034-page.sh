#!/usr/bin/env bash
# Probe for the tab of an agent whose program names a key (ADE-1034), on its own branch only.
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
echo "=== THE UNIT CASES"
bunx vitest run ui/src/accounts ui/src/i18n > unit.log 2>&1 || { failed=1; tail -60 unit.log; }
sed -E 's/\x1b\[[0-9;]*m//g' unit.log | grep -E "Test Files|  Tests|FAIL"
echo "=== THE FILE"
browser --project=webkit --project=chromium ui/e2e/named-key.spec.ts || failed=1
find . -path ./node_modules -prune -o -path ./frames -prune -o -name 'ade-1034-*.png' -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
ls frames
echo "=== THE NEIGHBOURS"
browser --project=chromium ui/e2e/reopened-agents.spec.ts ui/e2e/role-tab.spec.ts || failed=1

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
  browser --project=webkit --project=chromium ui/e2e/named-key.spec.ts -g "$7"
  local fell on
  fell=$(plain | sed -nE 's/^ +([0-9]+) failed.*/\1/p' | tail -1)
  on=$(plain | grep -E '^ +> +[0-9]+ [|]|^ +Error:' | grep -cF "$5")
  echo "fell: ${fell:-0}, on the named words: $on"
  if [ "${fell:-0}" -ge "$6" ] && [ "$on" = "$fell" ]; then
    echo "HALF RED: ${fell} fell, all on the named words"
  else
    echo "HALF PROVES NOTHING"; failed=1
  fi
  git checkout -q HEAD -- ui/src
}
K=ui/src/accounts/named-key.ts
half "any account that shows the plan counts as a newer check" $K "Date.parse(checked_at) > Date.parse(since)" "Date.parse(checked_at) > 0" "toHaveText([words])" 6 "."
half "an account registered with a key gets the line too" $K '    account?.kind === "subscription" &&
    usesPaidBilling(account)' '    account !== undefined &&
    usesPaidBilling(account)' "toHaveCount(0)" 1 "."
half "the words are cut in the narrow header" ui/src/core/core.css '.role-warning[data-whole] {
  white-space: normal;' '.role-warning[data-whole] {
  white-space: nowrap;' "the words are cut" 1 "800x640"
exit "$failed"
