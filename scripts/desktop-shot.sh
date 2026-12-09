#!/usr/bin/env bash
# ADE_E2E_SHOT for scripts/desktop-e2e.sh: one screenshot of the Weston output named by
# WAYLAND_DISPLAY, written to "$1". Weston runs with --debug, which lets weston-screenshooter
# capture; the tool writes wayland-screenshot-<time>.png into its working directory.
set -euo pipefail
dir=$(mktemp -d "${TMPDIR:-/tmp}/ade-shot.XXXXXX")
trap 'rm -rf -- "$dir"' EXIT
(cd "$dir" && timeout 15s weston-screenshooter >/dev/null 2>&1)
shot=$(find "$dir" -maxdepth 1 -name '*.png' | head -n 1)
if [[ -z $shot ]]; then
  echo "weston-screenshooter wrote no file" >&2
  exit 1
fi
mv -- "$shot" "$1"
