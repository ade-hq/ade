#!/usr/bin/env bash
# Probe for the narrow search field (ADE-1031), on its own branch only.
set -uo pipefail
failed=0
plain() { sed -E 's/\x1b\[[0-9;]*m//g' run.log; }
browser() {
  bun run e2e:browser --project=webkit --retries=0 --reporter=list ui/e2e/start-reason.spec.ts -g "beside the window's buttons" > run.log 2>&1
  local status=$?
  echo "exit $status"
  plain | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +> +[0-9]+ [|]" | cut -c1-600 | head -40
  return $status
}
echo "=== THE CASE"
browser || failed=1

css=ui/src/shell/shell.css
rule='padding: 0 5.5rem 0 2.75rem;'
if [ "$(grep -cF "$rule" $css)" != 1 ]; then echo "the rule is not there once"; exit 1; fi
sed -i 's/padding: 0 5.5rem 0 2.75rem;/padding: 0 0.5rem 0 9rem;/' $css
git diff -U0 -- $css | grep '^[-+@]'
bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
echo "=== HALF no room is kept for the hint, and the words stand further to the right"
browser
if plain | grep -qE "^ +1 failed" && plain | grep -qE "Error: ru, .*, the hint" && plain | grep -E '^ +> +[0-9]+ [|]' | grep -qE 'expect\((narrow|wide)\.gap'; then
  echo "HALF RED: the case fell on the words under the hint"
else
  echo "HALF PROVES NOTHING"
  failed=1
fi
exit "$failed"
