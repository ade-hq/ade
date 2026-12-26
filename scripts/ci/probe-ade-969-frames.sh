#!/usr/bin/env bash
# Frames for ADE-969, on its own branch only.
set -uo pipefail
if [[ $PART == before ]]; then
  git checkout -q 7d3466f6343ac44b7504b7973346231c6ac5bb36 -- ui/src || exit 1
  bun run build || exit 1
fi
bash scripts/browser-e2e.sh --retries=0 --reporter=list --project=chromium ui/e2e/probe-969-frames.spec.ts
