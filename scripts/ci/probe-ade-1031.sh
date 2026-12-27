#!/usr/bin/env bash
# Probe for the narrow search field (ADE-1031), on its own branch only.
set -uo pipefail
failed=0
mkdir -p frames
plain() { sed -E 's/\x1b\[[0-9;]*m//g' run.log; }
browser() {
  bun run e2e:browser --project=webkit --project=chromium --retries=0 --reporter=list ui/e2e/start-reason.spec.ts "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  plain | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -120
  return $status
}
echo "=== THE FILE"
browser || failed=1
ls frames

css=ui/src/shell/shell.css
rule='@container (width < 20rem) {'
if [ "$(grep -cF "$rule" $css)" != 1 ]; then echo "the rule is not there once"; exit 1; fi
sed -i 's/@container (width < 20rem) {/@container (width < 1rem) {/' $css
git diff -U0 -- $css | grep '^[-+@]'
bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
echo "=== HALF the hint stays in the narrow field"
browser -g "beside the window's buttons"
if plain | grep -qE "^ +[12] failed" && plain | grep -E '^ +> +[0-9]+ [|]' | grep -qF 'expect(hint, which).toBeHidden'; then
  echo "HALF RED: the case fell on the hint"
else
  echo "HALF PROVES NOTHING"
  failed=1
fi
exit "$failed"
