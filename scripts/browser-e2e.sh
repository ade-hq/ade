#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

# Playwright 1.65.2 on Ubuntu Noble supplies Chromium, WebKit and their system libraries.
image=mcr.microsoft.com/playwright@sha256:d25b33f3d4d72b7cdc149823ebe8ced8df5d9cd2ceb543cfc92e1bfac071d2e5
if [[ ${1:-} == --pull-image ]]; then
  case ${ADE_CONTAINER_ENGINE:-podman} in
    podman|docker) exec "${ADE_CONTAINER_ENGINE:-podman}" pull "$image" ;;
    *) echo "ADE_CONTAINER_ENGINE must be podman or docker" >&2; exit 1 ;;
  esac
fi

# ADE-751, a probe, never merged: a browser job runs one file.
if [[ -z ${ADE_PLAYWRIGHT_CONFIG:-} ]]; then set -- "$1" --repeat-each=3 accounts-search; fi

# ADE_PLAYWRIGHT_CONFIG picks another suite: scripts/desktop-e2e.sh runs the second browser of its
# LAN run (ui/e2e-lan) through this script.
config=${ADE_PLAYWRIGHT_CONFIG:-ui/playwright.config.ts}
if [[ ${ADE_PLAYWRIGHT_CONTAINER:-0} != 1 ]]; then
  exec node node_modules/@playwright/test/cli.js test --config "$config" "$@"
fi
# The browser suite runs without any network. The LAN run needs the host's: its browser opens the
# core's listener on the runner's home-network address.
network=${ADE_PLAYWRIGHT_NETWORK:-none}

mkdir -p artifacts/browser
case ${ADE_CONTAINER_ENGINE:-podman} in
  podman)
    exec podman run --rm --pull=missing --userns=keep-id --user "$(id -u):$(id -g)" \
      --network="$network" --shm-size=1g --security-opt label=disable \
      --env HOME=/tmp --env CI=true --env LIBGL_ALWAYS_SOFTWARE=1 \
      --env ADE_BROWSER_TIMINGS --env ADE_BROWSER_NIGHT \
      --volume "$PWD:/work:O" --volume "$PWD/artifacts:/work/artifacts:rw" --workdir /work \
      "$image" node node_modules/@playwright/test/cli.js test --config "$config" "$@"
    ;;
  # GitHub's hosted Ubuntu runners: rootful Docker with the runner's own user in the container.
  # Docker has no overlay mount, so the checkout is mounted as it is; the runner is thrown away.
  docker)
    exec docker run --rm --pull=missing --user "$(id -u):$(id -g)" \
      --network="$network" --shm-size=1g \
      --env HOME=/tmp --env CI=true --env LIBGL_ALWAYS_SOFTWARE=1 \
      --env ADE_BROWSER_TIMINGS --env ADE_BROWSER_NIGHT \
      --volume "$PWD:/work" --workdir /work \
      "$image" node node_modules/@playwright/test/cli.js test --config "$config" "$@"
    ;;
  *)
    echo "ADE_CONTAINER_ENGINE must be podman or docker" >&2
    exit 1
    ;;
esac
