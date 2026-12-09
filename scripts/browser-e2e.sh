#!/usr/bin/env bash
set -euo pipefail

if [[ ${ADE_PLAYWRIGHT_CONTAINER:-0} != 1 ]]; then
  exec node node_modules/@playwright/test/cli.js test --config ui/playwright.config.ts "$@"
fi

# Playwright 1.65.2 on Ubuntu Noble supplies Chromium, WebKit and their system libraries.
image=mcr.microsoft.com/playwright@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5
mkdir -p artifacts/browser
exec podman run --rm --pull=missing --userns=keep-id --user "$(id -u):$(id -g)" \
  --network=none --shm-size=1g --security-opt label=disable \
  --env HOME=/tmp --env CI=true --env LIBGL_ALWAYS_SOFTWARE=1 \
  --volume "$PWD:/work:O" --volume "$PWD/artifacts:/work/artifacts:rw" --workdir /work \
  "$image" node node_modules/@playwright/test/cli.js test --config ui/playwright.config.ts "$@"
