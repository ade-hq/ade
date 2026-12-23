#!/usr/bin/env bash
set -euo pipefail

# ADE-480: starts the built window without a display, where it must fail: with a non-zero exit code,
# within the bound, and with its reason in the log. Nothing silences the message, so the process
# that shows it runs too and has to end by itself. Then the message itself is shown under headless
# Weston, one frame per language in artifacts/desktop/. scripts/desktop-smoke.sh runs this.
#
#   desktop-failed-start.sh <ade-desktop>
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?

binary=$(realpath "$1")
mkdir -p artifacts/desktop .tmp
work=$(mktemp -d "$PWD/.tmp/failed-start.XXXXXXXX")
weston_pid=
message_pid=
cleanup() {
  local pid
  for pid in $message_pid $weston_pid; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  rm -rf -- "$work"
}
trap cleanup EXIT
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

if ! command -v weston >/dev/null; then
  echo "Weston unavailable; the message is not shown"
  exit 0
fi
export XDG_RUNTIME_DIR="$work/runtime" WAYLAND_DISPLAY=ade-message
# No panel, whose clock would change the picture, and no animation of a new window.
cat >"$work/weston.ini" <<'INI'
[shell]
panel-position=none
background-color=0xff5a6472
animation=none
startup-animation=none
locking=false
INI
weston --backend=headless --renderer=pixman --socket="$WAYLAND_DISPLAY" --config="$work/weston.ini" \
  --width=900 --height=420 --idle-time=0 --debug >artifacts/desktop/weston-message.log 2>&1 &
weston_pid=$!
for ((i = 0; i < 50; i++)); do
  [[ ! -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]] || break
  sleep 0.1
done

# Writes "$1" once three pictures in a row are the same and, with "$2", differ from that one.
settled() {
  local same=0 deadline=$((SECONDS + 10))
  rm -f "$work/last.png"
  while ((SECONDS < deadline)); do
    bash scripts/desktop-shot.sh "$work/now.png" || return 1
    if cmp -s "$work/now.png" "$work/last.png"; then same=$((same + 1)); else same=1; fi
    mv "$work/now.png" "$work/last.png"
    if ((same >= 3)) && { [[ -z ${2:-} ]] || ! cmp -s "$work/last.png" "$2"; }; then
      cp "$work/last.png" "$1"
      return 0
    fi
    sleep 0.2
  done
  return 1
}

settled "$work/empty.png" || fail "headless Weston shows no steady picture"
for language in ru:ru_RU en:en_US; do
  frame="artifacts/desktop/ade-480-message-${language%:*}.png"
  env -u DISPLAY -u LANGUAGE -u LC_ALL -u LC_MESSAGES -u LC_CTYPE LANG="${language#*:}.UTF-8" \
    GDK_BACKEND=wayland timeout --kill-after=3s 25s \
    "$binary" --start-failed /home/user/.local/state/ade/logs/desktop.log &
  message_pid=$!
  settled "$frame" "$work/empty.png" || fail "no message on the screen (${language%:*})"
  kill -0 "$message_pid" 2>/dev/null || fail "the message did not wait for its button"
  kill "$message_pid"
  wait "$message_pid" 2>/dev/null || true
  message_pid=
done
echo "The message was shown in Russian and English"
