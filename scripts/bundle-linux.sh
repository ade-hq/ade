#!/usr/bin/env bash
# The Linux package the owner installs: an RPM of the desktop window with the core beside it
# (platform.md 9.4: `bundled_exe("ade-core")`). The default tauri.conf.json declares no sidecar;
# only this script stages the core and passes the overlay that declares it.
set -euo pipefail

ade_launcher() {
  printf '%s\n' '#!/bin/sh' 'exec /usr/bin/ade-core --ade-cli "$@"'
}

check_ade_launcher() {
  node -e '
    const { bundle } = require("./app/src-tauri/tauri.rpm.conf.json");
    if (bundle.linux.rpm.files?.["/usr/bin/ade"] !== "binaries/ade") {
      throw Error("RPM config must map /usr/bin/ade to binaries/ade");
    }
  '
  ade_launcher | sh -n
}

check_ade_launcher
if [[ ${1:-} == --check-ade-cli ]]; then
  echo "RPM maps the ade launcher to /usr/bin/ade"
  exit 0
fi

# The RPM release number (ADE-10r): it grows with every build, so `dnf install` of a newer RPM
# upgrades the one installed. CI passes the workflow's run number; a local bundle names its own.
release=${ADE_BUILD_RELEASE:-}
if [[ ! $release =~ ^[1-9][0-9]{0,8}$ ]]; then
  echo "Set ADE_BUILD_RELEASE to the RPM release number, a positive integer (CI: the run number)" >&2
  exit 1
fi
# The build id compiled into the core and the window (crates/ade-platform/src/build_id.rs).
ADE_BUILD_COMMIT=${ADE_BUILD_COMMIT:-$(git rev-parse HEAD)}
export ADE_BUILD_RELEASE ADE_BUILD_COMMIT

node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
triple=$(rustc -vV | sed -n 's/^host: //p')
cargo build --locked --release -p ade-core --features sandbox --target-dir "$target"
# A release core cannot carry the test loopback: ade-core refuses it at compile time.
core="$target/release/ade-core"

staged=app/src-tauri/binaries
mkdir -p "$staged"
cp "$core" "$staged/ade-core-$triple"
cp "$target/release/ade-replay" "$staged/ade-replay-$triple"
ade_launcher > "$staged/ade"
chmod 0755 "$staged/ade"
trap 'rm -rf -- "$staged"' EXIT

export CARGO_TARGET_DIR="$target"
node node_modules/@tauri-apps/cli/tauri.js build --ci --no-bundle \
  --config app/src-tauri/tauri.rpm.conf.json
# The bundler derives both the RPM identity and desktop entry filename from
# productName. Override it only when packaging the already-built executable.
node node_modules/@tauri-apps/cli/tauri.js bundle --ci --bundles rpm \
  --config app/src-tauri/tauri.rpm.conf.json \
  --config "{\"productName\":\"ADE\",\"bundle\":{\"linux\":{\"rpm\":{\"release\":\"$release\"}}}}"

mkdir -p artifacts/desktop
rpm=$(find "$target/release/bundle/rpm" -maxdepth 1 -name '*.rpm' -newer "$staged/ade-core-$triple" | head -n 1)
if [[ -z $rpm ]]; then
  echo "The bundler produced no RPM" >&2
  exit 1
fi
if [[ $(basename "$rpm") != *"-$release."* ]]; then
  echo "The RPM $(basename "$rpm") does not carry release $release" >&2
  exit 1
fi
cp "$rpm" artifacts/desktop/
echo "RPM: artifacts/desktop/$(basename "$rpm")"
if command -v rpm >/dev/null; then
  rpm -qpi "$rpm" | sed -n '1,4p'
  rpm -qpl "$rpm"
  rpm -qpR "$rpm"
  # ADE-38: the package keeps the name ade, so `dnf install` of a newer RPM upgrades the one
  # installed; only the display name is adehq.
  package_name=$(rpm -qp --queryformat '%{NAME}' "$rpm")
  if [[ $package_name != ade ]]; then
    echo "The RPM package is named $package_name, not ade" >&2
    exit 1
  fi
  # An icon for every size that tauri.conf.json names.
  [[ $(rpm -qpl "$rpm" | grep -c '/apps/ade-desktop\.png$') == $(grep -c '"icons/[0-9x]*\.png"' app/src-tauri/tauri.conf.json) ]] ||
    { echo "The RPM lacks an icon size that tauri.conf.json names" >&2; exit 1; }
  if ! rpm -qpl "$rpm" | grep -qx '/usr/bin/ade-core'; then
    echo "The RPM does not hold the core at /usr/bin/ade-core" >&2
    exit 1
  fi
  if ! rpm -qpl "$rpm" | grep -qx '/usr/bin/ade-replay'; then
    echo "The RPM does not hold the sandbox stand-in at /usr/bin/ade-replay" >&2
    exit 1
  fi
  if ! rpm -qp --qf '[%{FILENAMES} %{FILEMODES:perms}\n]' "$rpm" | grep -qx '/usr/bin/ade -rwxr-xr-x'; then
    echo "The RPM does not hold an executable /usr/bin/ade" >&2
    exit 1
  fi
fi
