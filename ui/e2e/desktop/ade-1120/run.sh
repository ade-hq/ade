#!/usr/bin/env bash
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "Hosted CI only"; exit 2; }

repo=$PWD
fixture="$repo/ui/e2e/desktop/ade-1120"
out="$repo/artifacts"
mkdir -p "$out"
work=$(mktemp -d "${RUNNER_TEMP:?}/ade-1120.XXXXXX")
core_pid=
weston_pid=
window_pid=
cleanup() {
  local result=$?
  for pid in "$window_pid" "$core_pid" "$weston_pid"; do
    [[ -n $pid ]] || continue
    kill "$pid" 2>/dev/null || true
  done
  if [[ -f "$work/core.log" ]]; then
    cp -- "$work/core.log" "$out/core.log" || true
    tail -n 16 "$out/core.log" || true
  fi
  if [[ -f "$work/window.log" ]]; then
    grep -E '^ADE_E2E (ADE-1120 |finished|fail script)' "$work/window.log" >"$out/window.log" || true
  fi
  return "$result"
}
trap cleanup EXIT

root="$work/core"
projects="$work/projects"
export HOME="$work/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$work/cache"
export XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/run"
export ADE_E2E_ROOT="$root" ADE_E2E_INSTANCE="e2e$$" ADE_E2E_OUT="$out"
export ADE_E2E_SCRIPT="$work/window.js" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh"
export ADE_1120_CONTROL="$out/lan"
export GDK_BACKEND=wayland WAYLAND_DISPLAY=ade-1120
export LANG=ru_RU.UTF-8
unset DISPLAY DBUS_SESSION_BUS_ADDRESS LANGUAGE LC_ALL LC_MESSAGES LC_CTYPE GH_CONFIG_DIR GH_TOKEN GITHUB_TOKEN
install -d -m 0700 "$HOME" "$XDG_RUNTIME_DIR" "$root/config" "$projects/alpha" "$ADE_1120_CONTROL"
printf 'config_version = 1\nprojects_root = "%s"\nrelay_url = "http://127.0.0.1:47399"\napp_url = "http://127.0.0.1:47398"\n' "$projects" >"$root/config/config.toml"
git -C "$projects/alpha" init --quiet --initial-branch=main
# Use a fixture commit with no working-tree files.
{
  printf 'commit refs/heads/main\n'
  printf 'committer Desktop fixture <%s@%s> 1600000000 +0000\n' desktop-fixture example.test
  printf 'data 7\nfixture\n'
} | git -C "$projects/alpha" fast-import --quiet

node --input-type=module - "$(command -v node)" "$fixture/agent.mjs" "$fixture/window.js" "$ADE_E2E_SCRIPT" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [node, agent, source, target] = process.argv.slice(2);
const quote = (value) => "'" + value.replaceAll("'", "'\\''") + "'";
writeFileSync(target, "window.ADE_1120_AGENT_COMMAND = " +
  JSON.stringify(quote(node) + " " + quote(agent)) + ";\n" + readFileSync(source, "utf8"));
JS

for shell in kiosk kiosk-shell.so; do
  weston --backend=headless --renderer=pixman --shell="$shell" --socket="$WAYLAND_DISPLAY" \
    --width=3200 --height=950 --no-config --idle-time=0 --debug >>"$out/weston.log" 2>&1 &
  weston_pid=$!
  for ((i = 0; i < 50; i++)); do
    [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || break 2
    kill -0 "$weston_pid" 2>/dev/null || break
    sleep 0.1
  done
  kill "$weston_pid" 2>/dev/null || true
  wait "$weston_pid" || true
  weston_pid=
done
[[ -n $weston_pid && -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]
"$repo/target/debug/ade-core" --service --test-loopback "$root/port.json" --test-origin http://127.0.0.1 \
  --test-root "$root" --test-instance "$ADE_E2E_INSTANCE" >"$work/core.log" 2>&1 &
core_pid=$!
for ((i = 0; i < 300; i++)); do
  [[ ! -s "$root/port.json" ]] || break
  if ! kill -0 "$core_pid" 2>/dev/null; then
    echo 'Core exited during startup'
    if grep -qF 'instance_suffix' "$work/core.log"; then
      echo 'Core refused the test instance suffix'
    fi
    if grep -qF 'Usage: ade-core' "$work/core.log"; then
      echo 'Core refused the test command line'
    fi
    if grep -qF 'Address already in use' "$work/core.log"; then
      echo 'Core could not bind its socket'
    fi
    exit 1
  fi
  sleep 0.1
done
[[ -s "$root/port.json" ]]
"$repo/target/debug/ade-desktop" >"$work/window.log" 2>&1 &
window_pid=$!
exit_code=0
wait "$window_pid" || exit_code=$?
window_pid=
grep -E '^ADE_E2E (ADE-1120 |finished)' "$work/window.log" >"$out/window.log" || true
grep -E '^ADE-1120 (SENT |LOCK |RESIZE )' "$work/core.log" >"$out/core-counters.log" || true
/usr/bin/python3 "$fixture/summarize.py" "$out"
((exit_code == 0)) && grep -q '^ADE_E2E finished failures=0$' "$out/window.log"
