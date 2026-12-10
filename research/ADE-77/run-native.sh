#!/usr/bin/env bash
set -euo pipefail
umask 077
repo=$(git rev-parse --show-toplevel)
case ${1:-} in
  fast|slow|io) mode=$1 ;;
  *) echo 'usage: run-native.sh fast|slow|io' >&2; exit 2 ;;
esac
scratch=$(mktemp -d "$repo/.tmp/n77.XXXX")
source="$repo/research/ADE-77"
export HOME="$scratch/home" TMPDIR="$scratch/tmp"
export XDG_STATE_HOME="$scratch/state" XDG_DATA_HOME="$scratch/data"
export XDG_CACHE_HOME="$scratch/cache" XDG_CONFIG_HOME="$scratch/config"
export XDG_RUNTIME_DIR="$scratch/run" DBUS_SESSION_BUS_ADDRESS="unix:path=$scratch/no-session-bus"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export LANG=C.UTF-8 LC_ALL=C.UTF-8 GDK_BACKEND=x11
export ADE_PLATFORM_TRACE="$scratch/core-trace.ndjson"
export PATH="$HOME/bin:/usr/bin:/bin"
mkdir -p "$HOME/bin" "$TMPDIR" "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/ade" "$scratch/projects/fixture-alpha"
printf 'scratch %s\n' "$scratch"
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill -TERM "$pid" 2>/dev/null || true; done
  for pid in "${pids[@]}"; do wait "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf 'config_version = 1\nprojects_root = "%s"\n' "$scratch/projects" > "$XDG_CONFIG_HOME/ade/config.toml"
git -C "$scratch/projects/fixture-alpha" init -q -b main
git -C "$scratch/projects/fixture-alpha" -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm 'Fixture' --allow-empty
case "$mode" in
  slow)
    printf '#!/bin/sh\nsleep 0.150\nprintf "%%s\\n" "fixture-version"\n' > "$HOME/bin/claude"
    chmod 700 "$HOME/bin/claude"
    ;;
esac

core="$repo/target/release/ade-core"
db="$XDG_STATE_HOME/ade/ade.sqlite3"
socket="$XDG_RUNTIME_DIR/ade/core.sock"
if [[ "$mode" = io ]]; then
  strace -D -f -s 0 -ttt -T -yy -e trace=pread64,pwrite64,fdatasync,fsync \
    -P "$db" -P "$db-wal" -P "$db-shm" -o "$scratch/sqlite.strace" "$core" --service \
    >"$scratch/core.log" 2>&1 &
else
  "$core" --service >"$scratch/core.log" 2>&1 &
fi
core_pid=$!
pids+=("$core_pid")
for ((i=0; i<150; i++)); do
  [[ -S "$socket" ]] && break
  kill -0 "$core_pid" 2>/dev/null || { echo "core exited" >&2; exit 1; }
  sleep 0.04
done
[[ -S "$socket" ]]
node "$source/fixture.mjs" "$socket" "$scratch/projects" seed | tee "$scratch/fixture.ndjson"

if [[ "$mode" = io ]]; then
  node "$source/fixture.mjs" "$socket" "$scratch/projects" extend | tee -a "$scratch/fixture.ndjson"
  date +%s.%N > "$scratch/quiet-start"
  sleep 30
  date +%s.%N > "$scratch/active-start"
  node "$source/fixture.mjs" "$socket" "$scratch/projects" active | tee -a "$scratch/fixture.ndjson"
fi

Xvfb -displayfd 3 -screen 0 1280x900x24 -nolisten tcp -noreset 3>"$scratch/display" >"$scratch/xvfb.log" 2>&1 &
pids=("$!" "${pids[@]}")
for ((i=0; i<100; i++)); do [[ -s "$scratch/display" ]] && break; sleep 0.04; done
[[ -s "$scratch/display" ]]
export DISPLAY=":$(<"$scratch/display")"
unset WAYLAND_DISPLAY
cc -shared -fPIC -Wall -Wextra -Werror -o "$scratch/probe.so" "$source/webkit-probe.c" \
  $(pkg-config --cflags --libs webkit2gtk-4.1) -ldl
ADE_RESEARCH_SCRIPT="$source/screens.js" LD_PRELOAD="$scratch/probe.so" \
  "$repo/target/release/ade-desktop" >"$scratch/screens.ndjson" 2>"$scratch/desktop.log" &
pids=("$!" "${pids[@]}")

for ((i=0; i<200; i++)); do
  if rg -q '^\{"kind":"error"' "$scratch/screens.ndjson"; then
    echo "screen measurement stopped" >&2
    exit 1
  fi
  if rg -q '^\{"kind":"complete"' "$scratch/screens.ndjson"; then break; fi
  sleep 0.15
done
rg -q '^\{"kind":"complete"' "$scratch/screens.ndjson"
if [[ "$mode" = io ]]; then
  active_start=$(<"$scratch/active-start")
  remaining=$(awk -v start="$active_start" -v now="$(date +%s.%N)" 'BEGIN { printf "%.3f", (60 + start > now) ? 60 + start - now : 0 }')
  sleep "$remaining"
  date +%s.%N > "$scratch/active-end"
fi
node "$source/fixture.mjs" "$socket" "$scratch/projects" status | tee -a "$scratch/fixture.ndjson"
