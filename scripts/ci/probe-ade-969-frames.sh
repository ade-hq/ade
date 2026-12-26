#!/usr/bin/env bash
# The words of ADE-969 on the page, on its own branch only.
set -uo pipefail
case $PART in
unit) bun run test:ui ;;
browser) bash scripts/browser-e2e.sh --retries=0 --reporter=list --project=chromium ui/e2e/self-restart.spec.ts ;;
esac
