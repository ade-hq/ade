#!/usr/bin/env bash
set -euo pipefail

if [[ ${GITHUB_ACTIONS:-} != true || $(uname -s) != Darwin ]]; then
  echo 'Build the app on a GitHub-hosted macOS runner' >&2
  exit 1
fi

target=${1:-}
build_args=(--ci --target "$target" --bundles app)
case "$target" in
  aarch64-apple-darwin) arch=arm64 ;;
  x86_64-apple-darwin)
    arch=x86_64
    build_args+=(--no-sign)
    ;;
  *)
    echo "Expected aarch64-apple-darwin or x86_64-apple-darwin, got: $target" >&2
    exit 1
    ;;
esac

# The app overlay is also read by ordinary macOS Cargo checks. Declare the sidecar
# only for the package build where its target-specific executable has been staged.
node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release --target "$target" -p ade-core --bin ade-core
staged="app/src-tauri/binaries/ade-core-$target"
mkdir -p "$(dirname "$staged")"
install -m 0755 "$CARGO_TARGET_DIR/$target/release/ade-core" "$staged"
trap 'rm -f -- "$staged"' EXIT

node node_modules/@tauri-apps/cli/tauri.js build "${build_args[@]}" \
  --config '{"bundle":{"externalBin":["binaries/ade-core"]}}' -- --locked

app="$CARGO_TARGET_DIR/$target/release/bundle/macos/adehq.app"
launch_agent="$app/Contents/Library/LaunchAgents/io.github.dxvsi.ade.core.plist"
main_binary=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")
core_program=$(/usr/libexec/PlistBuddy -c 'Print :BundleProgram' "$launch_agent")
if [[ $core_program != Contents/MacOS/ade-core || ! -x "$app/$core_program" ||
  ! -x "$app/Contents/MacOS/$main_binary" ]]; then
  echo 'adehq.app must contain its executable and the LaunchAgent core executable' >&2
  exit 1
fi

find "$app" -print
find "$app" -type f -print0 | while IFS= read -r -d '' entry; do
  if [[ -x $entry || $(file -b "$entry") == Mach-O* ]]; then
    lipo -info "$entry"
    if [[ $(lipo -archs "$entry") != "$arch" ]]; then
      echo "Expected only $arch in $entry" >&2
      exit 1
    fi
  fi
done

if [[ $arch == arm64 ]]; then
  codesign --verify --deep --strict "$app"
fi

mkdir -p artifacts/desktop
ditto -c -k --keepParent "$app" "artifacts/desktop/adehq-macos-$arch.zip"
