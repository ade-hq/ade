#!/usr/bin/env bash
set -euo pipefail

export TMPDIR="$PWD/.tmp"
mkdir -p "$TMPDIR"
build=0.1.0-43+abcdef123456

bash scripts/build-phone.sh "$build"
cargo build --locked -p ade-phone --features relay-fixture --example phone-core
fixture="${CARGO_TARGET_DIR:-target}/debug/examples/phone-core"
if [[ $# -gt 0 ]]; then
  node ui/e2e-phone/run.mjs "$fixture" "$1"
else
  for project in chromium webkit; do
    node ui/e2e-phone/run.mjs "$fixture" "$project"
  done
fi
