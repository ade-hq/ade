#!/usr/bin/env bash
set -euo pipefail

# ADE-480: starts the built window without a display, where it must fail: with a non-zero exit code,
# within the bound, and with its reason in the log. Nothing silences the message, so the process
# that shows it runs too and has to end by itself. scripts/desktop-smoke.sh runs this.
#
#   desktop-failed-start.sh <ade-desktop>
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?

binary=$(realpath "$1")
mkdir -p artifacts/desktop .tmp
work=$(mktemp -d "$PWD/.tmp/failed-start.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -m 700 "$work/runtime"
log="$work/state/ade/logs/desktop.log"

start() {
  env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GDK_BACKEND \
    -u ADE_SMOKE_TEST -u ADE_NO_START_MESSAGE \
    XDG_RUNTIME_DIR="$work/runtime" XDG_STATE_HOME="$work/state" \
    timeout --kill-after=3s 25s "$binary" "$@"
}

fail() {
  echo "A failed desktop start: $1" >&2
  [[ ! -f $log ]] || cat "$log" >&2
  exit 1
}

build=$(start --version) || fail "--version ended with $?"
[[ ! -e $log ]] || fail "--version wrote a reason"

status=0
start || status=$?
case $status in
  0) fail "the exit code is 0" ;;
  124 | 137) fail "it did not end within 25 s" ;;
esac
[[ -f $log ]] || fail "no $log (exit code $status)"
cp "$log" artifacts/desktop/failed-start.log
grep -Fq " adehq ${build#ade-desktop } linux " "$log" || fail "the log names no build and system"
grep -Fq "Failed to initialize gtk backend" "$log" || fail "the log does not name the reason"
echo "A desktop start without a display ended with $status and left its reason"
