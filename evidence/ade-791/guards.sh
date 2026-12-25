#!/usr/bin/env bash
# Takes the mend of the form that stays mounted out of the product and runs the case that must
# see it, then runs the case on the product as it is.
set -uo pipefail

case_name="team's Agents tab says why its start is grey"

git checkout -q -- ui/src
python3 -I - ui/src/core/SingleAgent.tsx <<'PY' || { echo "::error::the mend was not found"; exit 1; }
import sys
path = sys.argv[1]
text = open(path, encoding="utf-8").read()
old = "if (left) setCameBack(true);"
assert text.count(old) == 1
open(path, "w", encoding="utf-8").write(text.replace(old, "void left;"))
PY
git diff --stat
bun run build > /dev/null || exit 1
bun run e2e:browser --project=chromium --workers="$(nproc)" --reporter=list \
  ui/e2e/local-server.spec.ts -g "$case_name" > run.log 2>&1
code=$?
grep -E '✓|✘|passed|failed|Error:|Expected|Received' run.log | head -30
[[ $code != 0 && $(grep -cE '^ +✘ ' run.log) == 1 ]] || { echo "::error::the case did not turn red (exit $code)"; exit 1; }
echo "RED AS WANTED: the form that stayed mounted gives no reason"

git checkout -q -- ui/src
bun run build > /dev/null || exit 1
echo "== the product as it is"
bun run e2e:browser --project=chromium --workers="$(nproc)" --reporter=list \
  ui/e2e/local-server.spec.ts -g "$case_name"
