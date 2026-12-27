#!/usr/bin/env bash
set -euo pipefail

[[ $GITHUB_REF == refs/heads/real/page-side/*/* && $(git rev-parse HEAD) == "$GITHUB_SHA" ]]
selector=${GITHUB_REF#refs/heads/real/page-side/}
selector=${selector%%/*}

case $selector in
  chromium-[1-6]) engine=chromium; parts=6 ;;
  webkit-[1-7]) engine=webkit; parts=7 ;;
  chromium-phone | webkit-phone) engine=${selector%-phone} ;;
  webkit-project-accounts-390) engine=webkit ;;
  *) echo 'Unknown page side-run suite' >&2; exit 1 ;;
esac

image=$(sed -nE 's/^image=(mcr\.microsoft\.com\/playwright@sha256:[0-9a-f]{64})$/\1/p' scripts/browser-e2e.sh)
[[ $image =~ ^mcr\.microsoft\.com/playwright@sha256:[0-9a-f]{64}$ ]]

case ${1:?} in
  prepare)
    if [[ $selector != *-phone ]]; then
      bun run build
    fi
    if docker image inspect "$image" >/dev/null 2>&1; then
      echo 'Pinned Playwright image: present'
    else
      echo 'Pinned Playwright image: downloading'
      bash scripts/browser-e2e.sh --pull-image
    fi
    ;;
  test)
    export ADE_BROWSER_TIMINGS=1 ADE_BROWSER_NIGHT=false
    case $selector in
      *-phone)
        export CARGO_TARGET_DIR="$RUNNER_TEMP/ade-phone-target"
        minutes=14
        [[ $engine == chromium ]] || minutes=18
        timeout "${minutes}m" bun run e2e:phone "$engine"
        ;;
      webkit-project-accounts-390)
        timeout 15m bun run e2e:browser ui/e2e/role-tab.spec.ts --project=webkit --workers=4 \
          --grep 'project accounts can be ordered and saved at 390px'
        ;;
      *)
        minutes=9
        [[ $engine == chromium ]] || minutes=15
        timeout "${minutes}m" bun run e2e:browser --project="$engine" --workers=4 \
          --shard="${selector##*-}/$parts"
        ;;
    esac
    ;;
  *) exit 2 ;;
esac
