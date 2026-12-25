#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

# A probe, never merged: the unit breaks in one leg, two browser breaks in the other.
if [[ $1 == chromium ]]; then
  exec node scripts/breaks-748.mjs
fi
sed -i 's/^    refuse(true);$//' ui/src/phone/press.ts
sed -i 's/!client() || elsewhere() || action.running()/!client() || action.running()/' ui/src/core/ProjectTerminals.tsx
sed -i 's/disabled={props.controls.elsewhere()}//' ui/src/core/SingleAgent.tsx
git diff --stat
export TMPDIR="$PWD/.tmp"
mkdir -p "$TMPDIR"

target=${CARGO_TARGET_DIR:-target}
fixture="$target/debug/examples/phone-core"
core="$target/debug/ade-core"

if [[ ! -f ui/dist/index.html ]]; then
  bun run build
fi

# Exercise the named release directory using the same compile-time identity as packaging.
ADE_BUILD_RELEASE=43 ADE_BUILD_COMMIT="$(git rev-parse HEAD)" \
  cargo build --locked -p ade-core --features test-loopback --bin ade-core
cargo build --locked -p ade-phone --features relay-fixture --example phone-core
version="$("$core" --version)"
build=${version#ade-core }
bash scripts/build-phone.sh "$build"

# ADE-167: the control suite starts its core in a delegated scope of the
# systemd user manager, which a hosted runner starts only once it is set up.
if [[ ${GITHUB_ACTIONS:-} == true && ! -S /run/user/$(id -u)/bus ]]; then
  bash scripts/ci/hosted-setup.sh user-bus
fi

projects=(chromium webkit)
if [[ $# -gt 0 ]]; then
  projects=("$1")
fi
node ui/e2e-phone/run.mjs "$fixture" chromium "$build" "$core" windows
