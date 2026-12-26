#!/usr/bin/env bash
# Probe for the read of the plan on Overview, on its own branch only.
set -uo pipefail
case $PART in
page) ;;
g77) at=04f5c0a8c71306a597dff00d8f1848d269669aba ;;
main) at=7d3466f6343ac44b7504b7973346231c6ac5bb36 ;;
esac
if [[ -n ${at:-} ]]; then
  git fetch -q --depth=1 origin "$at" && git rm -rq ui contracts && git checkout -q "$at" -- ui contracts package.json bun.lock || exit 1
  bun install --frozen-lockfile && bun run build || exit 1
fi
bash scripts/browser-e2e.sh --retries=0 --reporter=list --project=chromium --repeat-each=10 --grep "open stopped rows read only one project plan" ui/e2e/roster-start.spec.ts > run.log 2>&1
status=$?
cat run.log
echo "HALF $PART: exit $status; $(grep -E '^ +[0-9]+ (failed|passed)' run.log | tr '\n' ' '); $(grep -oE 'roster-start.spec.ts:[0-9]+:[0-9]+$' run.log | sort | uniq -c | tr '\n' ' ')"
exit 0
