#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only. It ends red when either half does.
set -uo pipefail
bad=0
bun run test:ui src/core/comes-back src/i18n
status=$?
echo "=== unit: exit $status"
((status)) && bad=1
bun run build
bun run e2e:browser comes-back stop-reasons
status=$?
echo "=== browser: exit $status"
((status)) && bad=1
exit $bad
