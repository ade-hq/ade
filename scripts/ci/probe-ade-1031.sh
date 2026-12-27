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
sed -i 's/@container (width < 20rem) {/@container (width < 22rem) {/' $css
if ! git diff -U0 -- $css | grep '^[-+@]'; then echo "nothing was changed"; exit 1; fi
bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
echo "=== HALF the hint goes under the system's buttons too"
browser
if plain | grep -qE "^ +1 failed" && plain | grep -qF "Error: ru, system" && plain | grep -E '^ +> +[0-9]+ [|]' | grep -qF 'expect(hint, which).toBeVisible'; then
  echo "HALF RED: the case fell on the hint under the system's buttons"
else
  echo "HALF PROVES NOTHING"
  failed=1
fi
exit "$failed"
