#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
cargo build --locked --release -p ade-desktop -p ade-core --target-dir "$target"
binary="$target/release/ade-desktop"

mkdir -p artifacts/desktop .tmp
logs="$PWD/artifacts/desktop"
# ADE-280, round 1 only: foot's reference shots of the terminal rendering sample; never fatal.
bash scripts/ci/terminal-reference.sh || echo "terminal reference failed" >&2
runtime=$(mktemp -d "$PWD/.tmp/desktop.XXXXXXXX")
weston_pid=
cleanup() {
  if [[ -n $weston_pid ]]; then
    kill "$weston_pid" 2>/dev/null || true
    wait "$weston_pid" 2>/dev/null || true
  fi
  rm -rf -- "$runtime"
}
trap cleanup EXIT
export XDG_RUNTIME_DIR="$runtime" ADE_SMOKE_TEST=1
export XDG_CONFIG_HOME="$runtime/config" XDG_CACHE_HOME="$runtime/cache" XDG_DATA_HOME="$runtime/data"

if command -v weston >/dev/null; then
  weston --backend=headless --renderer=pixman --socket=ade-test \
    --width=1200 --height=800 --no-config --idle-time=0 >"$logs/weston.log" 2>&1 &
  weston_pid=$!
  for ((attempt = 0; attempt < 50; attempt++)); do
    [[ ! -S $runtime/ade-test ]] || break
    kill -0 "$weston_pid" 2>/dev/null || break
    sleep 0.1
  done
fi

smoke() {
  local log=$1 status=0
  shift
  timeout --kill-after=3s 25s "$@" 2>&1 | tee "$log" || status=$?
  if ! grep -Fxq ADE_UI_READY "$log"; then
    echo "ADE desktop exited without signaling ADE_UI_READY (status $status)" >&2
    return 1
  fi
  if ((status != 0)); then
    echo "ADE desktop signaled ready but exited unsuccessfully (status $status)" >&2
  fi
  return "$status"
}

if [[ -S $runtime/ade-test ]]; then
  echo "Starting ADE desktop under headless Weston"
  if smoke "$logs/desktop-weston.log" \
    env -u DISPLAY WAYLAND_DISPLAY=ade-test GDK_BACKEND=wayland "$binary"; then
    exit 0
  fi
  if grep -Fxq ADE_UI_READY "$logs/desktop-weston.log"; then
    exit 1
  fi
  echo "Weston run did not signal ready; retrying under Xvfb"
else
  echo "Weston unavailable; starting ADE desktop under Xvfb"
fi
smoke "$logs/desktop-xvfb.log" \
  xvfb-run --auto-servernum --server-args='-screen 0 1200x800x24' \
  env -u WAYLAND_DISPLAY GDK_BACKEND=x11 "$binary"
