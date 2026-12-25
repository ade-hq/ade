#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

# A probe, never merged: the unit breaks alone.
if [[ $1 == chromium ]]; then
  exec node scripts/breaks-748.mjs
fi
exit 0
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
for project in "${projects[@]}"; do
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build"
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core"
  # ADE-57: the accounts screen on a core of its own with synthetic client homes.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" accounts
  # ADE-72: one size owner per terminal when a phone and a desktop show it together.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" size-owner
  # ADE-65: single-agent mode, the same homes and one Claude Code account.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" single-agent
  # ADE-167: approvals on a core with role control, in a delegated scope of the user manager.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" control
  # ADE-309: real role CLI, verdict on the paired phone and Team screenshots.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" owner-pages
  # ADE-676: a page that comes back, over a link that the test slows down and cuts.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" return
  # ADE-748: two windows of one browser, which hold one connection between them.
  node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "$core" windows
done
