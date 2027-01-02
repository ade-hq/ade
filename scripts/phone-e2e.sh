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

# ADE-1161: CI runs each browser in two parts of about equal measured time. Without a
# part, every group runs. check-policy pins everything from here to the end.
part=all
if [[ $# -gt 1 ]]; then
  if [[ $# -ne 2 || ($2 != 1 && $2 != 2) ]]; then
    echo "Usage: bash scripts/phone-e2e.sh [chromium|webkit [1|2]]" >&2
    exit 2
  fi
  part=$2
fi
projects=(chromium webkit)
if [[ $# -gt 0 ]]; then
  projects=("$1")
fi
phone_group() {
  if [[ $part == all || $part == "$1" ]]; then
    node ui/e2e-phone/run.mjs "$fixture" "$project" "$build" "${@:2}"
  fi
}
for project in "${projects[@]}"; do
  phone_group 1
  phone_group 2 "$core"
  # ADE-57: the accounts screen on a core of its own with synthetic client homes.
  phone_group 1 "$core" accounts
  # ADE-72: one size owner per terminal when a phone and a desktop show it together.
  phone_group 1 "$core" size-owner
  # ADE-65: single-agent mode, the same homes and one Claude Code account.
  phone_group 2 "$core" single-agent
  # ADE-167: approvals on a core with role control, in a delegated scope of the user manager.
  phone_group 1 "$core" control
  # ADE-309: real role CLI, verdict on the paired phone and Team screenshots.
  phone_group 2 "$core" owner-pages
  # ADE-676: a page that comes back, over a link that the test slows down and cuts.
  phone_group 2 "$core" return
  # ADE-748: two windows of one browser, which hold one connection between them.
  phone_group 2 "$core" windows
  # ADE-1206: pictures and files over LAN and the relay, with a real core.
  phone_group 1 "$core" attachments
  # ADE-1269: paired playback on isolated cores with the voice missing and installed.
  phone_group 2 "$core" speech
done
