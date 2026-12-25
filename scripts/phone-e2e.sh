#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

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

# ADE-676, a probe: the page before and after the change, wasm included, with one
# core on one machine, each browser in the other order.
site=.tmp/phone-site
mv "$site" .tmp/phone-site-after
git apply -R ui/e2e-phone/change.patch
bash scripts/build-phone.sh "$build"
mv "$site" .tmp/phone-site-before
measure() {
  rm -rf "$site"
  cp -r ".tmp/phone-site-$2" "$site"
  printf %s "$2" > .tmp/probe-page
  node ui/e2e-phone/run.mjs "$fixture" "$1" "$build" "$core" return
  mkdir -p artifacts/phone/pictures
  find artifacts/phone/return -name '*.png' -exec cp {} artifacts/phone/pictures/ \;
}
measure chromium before
measure chromium after
measure webkit after
measure webkit before
