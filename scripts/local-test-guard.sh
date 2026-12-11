#!/bin/sh
# ADE-86: test runners refuse to run on the owner's workstation. The shell twin of
# scripts/local-test-guard.mjs, with the same rules; read the header there.
#
#   local-test-guard.sh --script <path of the script being run>
#       at the top of an e2e shell script; exits 2 when refused.
#   local-test-guard.sh --cargo-runner <binary> [arguments...]
#       the test-binary runner of .cargo/config.toml for Linux. Cargo hands over every executable it
#       runs: a test or bench binary (in `deps`, or in `build/<package>/<hash>/out` with Cargo's
#       split build directory) is checked, anything else (`cargo run`) starts as it is. Doc tests are started by rustdoc and never pass through a runner.
#
# POSIX sh and nothing else, so a Linux machine without Node still runs `cargo test`.
marker="${HOME:-/nonexistent}/.config/ade/no-local-tests"
mode=${1:-}
[ $# -eq 0 ] || shift

if [ "$mode" = --cargo-runner ]; then
  guarded=
  [ -z "${CI:-}" ] && [ -e "$marker" ] && guarded=1
  if [ -z "$guarded" ]; then exec "$@"; fi
  case $1 in */deps/* | deps/* | */build/*/out/* | build/*/out/*) ;; *) exec "$@" ;; esac
  kind="cargo test binary $1"
else
  [ "$mode" = --script ] || {
    echo "usage: local-test-guard.sh --script <path> | --cargo-runner <binary> [args...]" >&2
    exit 64
  }
  [ -z "${CI:-}" ] && [ -e "$marker" ] || exit 0
  kind="script $1"
fi

allowed=${ADE_ALLOW_LOCAL_MEASURE:-}
if [ -n "$allowed" ]; then
  if [ "${ADE_LOCAL_TEST_GUARD_PASSED:-}" = "$allowed" ]; then
    [ "$mode" != --cargo-runner ] || exec "$@"
    exit 0
  fi
  if want=$(realpath -m -- "$allowed" 2>/dev/null) && have=$(realpath -m -- "$1" 2>/dev/null) &&
    [ "$want" = "$have" ]; then
    echo "ade-local-test-guard: $kind allowed by ADE_ALLOW_LOCAL_MEASURE=$want" >&2
    [ "$mode" != --cargo-runner ] || exec "$@"
    exit 0
  fi
fi
echo "ade-local-test-guard: refused $kind: tests do not run on this workstation (marker ~/.config/ade/no-local-tests); they run in CI. A measurement the task approves runs as ADE_ALLOW_LOCAL_MEASURE=<its one script or test file> with that file alone." >&2
exit 2
