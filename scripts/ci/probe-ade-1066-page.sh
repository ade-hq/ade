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
echo "=== THE FILE"
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts || failed=1
L=ui/src/core/LettersHeldLine.tsx
python3 - $L <<'PY' || exit 1
import sys
text = open(sys.argv[1], encoding="utf8").read()
old = "      held()?.signed_out &&\n"
assert text.count(old) == 1, text.count(old)
open(sys.argv[1], "w", encoding="utf8").write(text.replace(old, old + '      held()?.id.startsWith("payer_unanswered:1:7") &&\n'))
PY
echo "=== HALF the way to the sign-in stands only on the first line"; git diff -U0 -- ui/src | grep '^[-+@]'
[ -n "${DRY:-}" ] && { git checkout -q HEAD -- ui/src; exit 0; }
bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
browser --project=chromium ui/e2e/letters-held.spec.ts -g "leads to the sign-in"
fell=$(plain | sed -nE 's/^ +([0-9]+) failed.*/\1/p' | tail -1)
on=$(plain | grep -E '^ +Error:' | grep -cF "the way to the sign-in after the silence")
echo "fell: ${fell:-0} of 4, on the named words: $on"
if [ "${fell:-0}" = 4 ] && [ "$on" = 4 ]; then echo "HALF RED: 4 fell, all on the named words"; else echo "HALF PROVES NOTHING"; failed=1; fi
git checkout -q HEAD -- ui/src
exit "$failed"
