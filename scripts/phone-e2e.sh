#!/usr/bin/env bash
set -euo pipefail

export TMPDIR="$PWD/.tmp"
mkdir -p "$TMPDIR"
build=0.1.0-43+abcdef123456

bash scripts/build-phone.sh "$build"
cargo build --locked -p ade-phone --features relay-fixture --example phone-core
fixture="${CARGO_TARGET_DIR:-target}/debug/examples/phone-core"

if [[ -n ${ADE_PHONE_CURSOR_BASE:-} ]]; then
  # Use the exact pre-fix UI with the current regression scenario and native fixture.
  proof=$(mktemp -d "$TMPDIR/phone-cursor-before.XXXXXX")
  before="$proof/site"
  git archive "$ADE_PHONE_CURSOR_BASE" ui package.json | tar -x -C "$proof"
  ln -s "$PWD/node_modules" "$proof/node_modules"
  (
    cd "$proof"
    node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --mode phone-loader \
      --outDir "$before" --emptyOutDir
    mv "$before/phone.html" "$before/index.html"
    node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --mode phone-app \
      --outDir "$before/ui/$build" --emptyOutDir
  )
  cp "$TMPDIR/phone-site/"ade_phone{.js,_bg.wasm} "$before/"
  result=artifacts/phone/cursor-expired-before.log
  if ADE_PHONE_TEST_SITE="$before" node ui/e2e-phone/run.mjs "$fixture" chromium >"$result" 2>&1; then
    echo "Expected the expired-cursor scenario to fail before the fix" >&2
    exit 1
  fi
  if ! grep -F 'Error: An expired cursor must recover with a fresh snapshot' "$result"; then
    cat "$result" >&2
    exit 1
  fi
fi

if [[ $# -gt 0 ]]; then
  node ui/e2e-phone/run.mjs "$fixture" "$1"
else
  for project in chromium webkit; do
    node ui/e2e-phone/run.mjs "$fixture" "$project"
  done
fi
