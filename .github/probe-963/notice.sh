#!/usr/bin/env bash
set -euo pipefail

language=$1
width=$2
payload="artifacts/ade-963-core/$language.json"
title=$(jq -er .notice_title "$payload")
body=$(jq -er .notice "$payload")
dunst >"artifacts/ade-963-core/dunst-$language-$width.log" 2>&1 &
desktop=$!
trap 'kill "$desktop" 2>/dev/null || true' EXIT
for round in {1..30}; do
  if dunstctl is-paused >/dev/null 2>&1; then
    notify-send --app-name=adehq --expire-time=15000 "$title" "$body"
    break
  fi
  sleep 0.1
done
for round in {1..30}; do
  if [[ $(dunstctl count displayed) == 1 ]]; then
    import -window root "artifacts/ade-963-core/notice-$language-$width.png"
    exit
  fi
  sleep 0.1
done
echo 'The notification was not displayed.' >&2
exit 1
