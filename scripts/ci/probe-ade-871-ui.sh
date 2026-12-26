#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only.
set -uo pipefail
(cd ui && bunx vitest run src/core/comes-back.test.ts src/i18n)
echo "=== unit: exit $?"
bun run build
bun run e2e:browser comes-back stop-reasons
echo "=== browser: exit $?"
