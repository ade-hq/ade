#!/usr/bin/env bash
# ADE-1206 probe, branch real/ade-1206-native-drop only. Hosted runners only: it refuses without CI.
#
#   linux-x11.sh <ade-desktop, current setting> <ade-desktop, dragDropEnabled false> <ade-core>
#
# Drags a real file under Xvfb from a GTK drag source (drag-source.py) with the pointer moved by
# xdotool, and reports what arrives:
#   A  on the control's own GTK drop target: shows that this runner carries a real X11 drop;
#   B  on the adehq window built with the current setting;
#   C  on the adehq window built with dragDropEnabled false;
#   D  the page's own synthetic drop, dispatched by page.js after B and after C.
# One "ARM linux-x11 ..." line per arm. The log names the fixture by file name, size and hash only.
set -euo pipefail

if [[ -z ${CI:-} ]]; then
  echo "This probe runs on hosted runners only" >&2
  exit 2
fi
if (($# != 3)); then
  echo "Usage: $0 <ade-desktop B> <ade-desktop C> <ade-core>" >&2
  exit 2
fi
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if [[ -z ${ADE_DROP_INSIDE:-} ]]; then
  exec env ADE_DROP_INSIDE=1 xvfb-run --auto-servernum \
    --server-args='-screen 0 1600x900x24 -noreset' bash "${BASH_SOURCE[0]}" "$@"
fi

desktop_b=$(realpath "$1")
desktop_c=$(realpath "$2")
core=$(realpath "$3")
out="$PWD/artifacts/native-drop"
mkdir -p "$out"
work=$(mktemp -d "${RUNNER_TEMP:-/tmp}/ade-drop.XXXXXX")
pids=()
cleanup() {
  for pid in "${pids[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  wait 2>/dev/null || true
}
trap cleanup EXIT

# The fixture: a 1x1 PNG from fixed bytes, made here and never committed.
fixture="$work/ade-1206-drop.png"
printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==' |
  base64 -d >"$fixture"
name=$(basename "$fixture")
size=$(stat -c %s "$fixture")
hash=$(sha256sum "$fixture" | cut -d' ' -f1)
echo "FIXTURE name=$name size=$size sha256=$hash"

shot() {
  if command -v import >/dev/null; then
    import -window root "$out/$1.png" 2>/dev/null || true
  fi
}
await_line() { # <file> <fixed text> <tenths of a second>
  local i
  for ((i = 0; i < $3; i++)); do
    if grep -Fq -- "$2" "$1" 2>/dev/null; then return 0; fi
    sleep 0.1
  done
  return 1
}
# Press on the source, move as a hand does, and let go on the target.
drag() { # <from x> <from y> <to x> <to y> <name of the picture>
  local i
  xdotool mousemove "$1" "$2"
  sleep 0.3
  xdotool mousedown 1
  sleep 0.2
  for ((i = 1; i <= 20; i++)); do
    xdotool mousemove $(($1 + ($3 - $1) * i / 20)) $(($2 + ($4 - $2) * i / 20))
    sleep 0.05
  done
  for i in 4 -4 2 0; do
    xdotool mousemove $(($3 + i)) $(($4 + i))
    sleep 0.1
  done
  sleep 0.5
  shot "$5-held"
  xdotool mouseup 1
  sleep 0.5
  shot "$5-after"
}

source_x=1400 source_y=20
python3 "$here/drag-source.py" source "$fixture" "$source_x" "$source_y" >"$out/source.log" 2>&1 &
pids+=($!)
await_line "$out/source.log" "READY source" 100 || {
  cat "$out/source.log"
  echo "ARM linux-x11 A control=failed reason=no-drag-source"
  exit 1
}

echo "--- arm A: the control target"
python3 "$here/drag-source.py" target 1400 300 >"$out/control.log" 2>&1 &
control=$!
pids+=("$control")
await_line "$out/control.log" "READY target" 100 || true
drag $((source_x + 90)) $((source_y + 90)) 1490 390 control
await_line "$out/control.log" "CONTROL drop" 100 || true
cat "$out/source.log" "$out/control.log"
kill "$control" 2>/dev/null || true
if grep -Fxq "CONTROL drop name=$name size=$size sha256=$hash" "$out/control.log"; then
  echo "ARM linux-x11 A control=received identity=match"
else
  echo "ARM linux-x11 A control=failed"
  echo "The control received no drop: nothing is concluded about adehq on this system"
  exit 1
fi

# A test core of its own, as scripts/desktop-e2e.sh starts one.
root="$work/root"
home="$work/home"
install -d -m 0700 "$root" "$root/config" "$work/runtime"
mkdir -p "$home/project" "$home/.config"
printf 'config_version = 1\nprojects_root = "%s"\nrelay_url = "%s"\napp_url = "%s"\n' \
  "$home/project" "http://127.0.0.1:47399" "http://127.0.0.1:47398" >"$root/config/config.toml"
unset DBUS_SESSION_BUS_ADDRESS GH_CONFIG_DIR GH_TOKEN GITHUB_TOKEN
export HOME="$home" XDG_CONFIG_HOME="$home/.config" XDG_CACHE_HOME="$work/cache" \
  XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/runtime"
suffix="drop$$"
"$core" --service --test-loopback "$root/port.json" --test-origin http://127.0.0.1 \
  --test-root "$root" --test-instance "$suffix" >"$out/core.log" 2>&1 &
core_pid=$!
pids+=("$core_pid")
for ((i = 0; i < 300; i++)); do
  [[ ! -s $root/port.json ]] || break
  kill -0 "$core_pid" 2>/dev/null || break
  sleep 0.1
done
if [[ ! -s $root/port.json ]]; then
  tail -n 40 "$out/core.log"
  echo "ARM linux-x11 B adehq=not-started reason=no-test-core"
  exit 1
fi

status=0
verdict() { # <arm> <log>
  local arm=$1 log=$2 before after native=no dom=no identity=none trusted=n/a line got
  before=$(sed '/drop-probe native-phase-over/,$d' "$log")
  after=$(sed -n '/drop-probe native-phase-over/,$p' "$log")
  if line=$(grep -m1 -F 'ADE_E2E native-drop kind=drop' <<<"$before"); then
    native=yes
    got=$(sed -n 's/.* hex=\([0-9a-f]*\).*/\1/p' <<<"$line" | xxd -r -p | sha256sum | cut -d' ' -f1)
    if [[ $line == *" name=$name size=$size "* && $got == "$hash" ]]; then
      identity=match
    else
      identity=differs
    fi
  fi
  if line=$(grep -m1 -E 'drop-probe dom phase=native kind=drop ' <<<"$before"); then
    trusted=$(sed -n 's/.* trusted=\([a-z]*\).*/\1/p' <<<"$line")
    if [[ $line == *" files=0"* ]]; then
      dom=empty
    else
      dom=yes
      if [[ $line == *" name=$name size=$size sha256=$hash"* ]]; then
        [[ $identity == differs ]] || identity=match
      else
        identity=differs
      fi
    fi
  fi
  echo "ARM linux-x11 $arm native=$native dom=$dom identity=$identity trusted=$trusted"
  native=no dom=no trusted=n/a
  ! grep -q -F 'ADE_E2E native-drop' <<<"$after" || native=yes
  if line=$(grep -m1 -E 'drop-probe dom phase=synthetic kind=drop ' <<<"$after"); then
    dom=yes
    trusted=$(sed -n 's/.* trusted=\([a-z]*\).*/\1/p' <<<"$line")
  fi
  echo "ARM linux-x11 D(after $arm) synthetic native=$native dom=$dom trusted=$trusted"
}
adehq() { # <arm> <binary>
  local arm=$1 log="$out/adehq-$1.log" notes="$out/notes-$1" pid window
  echo "--- arm $arm: the adehq window"
  mkdir -p "$notes/lan"
  env -u WAYLAND_DISPLAY GDK_BACKEND=x11 LANG=en_US.UTF-8 \
    LIBGL_ALWAYS_SOFTWARE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 \
    ADE_E2E_ROOT="$root" ADE_E2E_INSTANCE="$suffix" ADE_E2E_OUT="$notes" \
    ADE_E2E_SCRIPT="$here/page.js" "$2" >"$log" 2>&1 &
  pid=$!
  pids+=("$pid")
  if ! await_line "$log" "drop-probe ready" 900; then
    tail -n 40 "$log"
    echo "ARM linux-x11 $arm adehq=not-started reason=page-not-ready"
    status=1
    kill "$pid" 2>/dev/null || true
    return
  fi
  window=$(xdotool search --onlyvisible --name '^adehq$' | tail -n 1)
  xdotool getwindowgeometry "$window" | sed 's/^/adehq window: /'
  eval "$(xdotool getwindowgeometry --shell "$window")"
  sleep 1
  drag $((source_x + 90)) $((source_y + 90)) $((X + WIDTH / 2)) $((Y + HEIGHT / 2)) "adehq-$arm"
  sleep 3
  printf 'driver\n' >"$notes/lan/drop-done.tmp"
  mv "$notes/lan/drop-done.tmp" "$notes/lan/drop-done"
  for ((i = 0; i < 300; i++)); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.1
  done
  kill "$pid" 2>/dev/null || true
  grep -E '^ADE_E2E ' "$log" | grep -v -F 'kind=over' || true
  echo "over lines: $(grep -c -F 'native-drop kind=over' "$log" || true)"
  if ! grep -Fq 'ADE_E2E finished failures=0' "$log"; then
    echo "ARM linux-x11 $arm adehq=unfinished"
    status=1
    return
  fi
  verdict "$arm" "$log"
}
adehq B "$desktop_b"
adehq C "$desktop_c"
cat "$out/source.log"
exit "$status"
