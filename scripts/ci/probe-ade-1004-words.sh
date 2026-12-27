#!/usr/bin/env bash
# Probe for the words of the wait for the last adehq (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
b=ui/e2e/core-build.spec.ts
browser() {
  bun run e2e:browser --retries=0 --reporter=list --project=webkit $b "$@" > run.log 2>&1; local status=$?; echo "exit $status"
  sed -i -E 's/\x1b\[[0-9;]*m//g' run.log
  grep -aE "^ +(✓|✘|ok|x|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" run.log | cut -c1-300 | head -60
  return $status
}
echo "=== THE FILE'S CASES, webkit"; browser || failed=1
grep -aq "one text of two sentences" run.log || { echo "THE CASE DID NOT RUN"; failed=1; }
echo "=== HALF the two sentences spread over the strip"
python3 - <<'PY' || exit 1
name = "ui/src/core/core.css"
old = '.core-status[data-core="waiting-for-previous"] p {\n  flex: 0 1 auto;'
text = open(name, encoding="utf8").read()
assert text.count(old) == 1
open(name, "w", encoding="utf8").write(text.replace(old, old.replace("0 1 auto", "1 1 14rem")))
PY
bun run build > /dev/null 2>&1 || { echo "THE HALF DID NOT BUILD"; exit 1; }
if browser -g "one text of two sentences"; then echo "HALF PROVES NOTHING"; failed=1
elif grep -aqE "^ +> +[0-9]+ [|] +expect\(second\.left - first\.right\)" run.log; then echo "HALF RED on the distance between the words"
else echo "HALF RED ELSEWHERE"; failed=1; fi
exit "$failed"
