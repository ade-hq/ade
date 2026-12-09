#!/usr/bin/env bash
# The desktop window on a real core (ADE-10o). Builds the window with the `e2e` feature and the
# core with the test loopback, makes two scratch repositories under a scratch projects folder,
# starts the core under a test root (`root_override`, `instance_suffix`), then runs the window:
# under headless Weston's kiosk shell at 1440x900 and 390x844, with screenshots, or under Xvfb at
# the default size without them. The checks run inside the window (ui/e2e/desktop/real-core.js)
# and print `ADE_E2E pass|fail <check>`; any failure fails this script.
#
# ADE_E2E_BREAK=<patch> applies one deliberate break to the source tree for this run and reverts
# it afterwards, to show a check going red.
set -euo pipefail

repo=$PWD
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
out="$repo/artifacts/desktop-e2e"
rm -rf -- "$out"
mkdir -p "$out"

if [[ -n ${ADE_E2E_BREAK:-} ]]; then
  git apply "$ADE_E2E_BREAK"
  trap 'git apply -R "$ADE_E2E_BREAK"; node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn' EXIT
  node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
fi

# The e2e feature must refuse a build without debug assertions, as ade-core's test-loopback does:
# checking ade-desktop alone without them stands in for a release build.
if cargo check --locked -p ade-desktop --features e2e --target-dir "$target" \
  --config 'profile.dev.package.ade-desktop.debug-assertions=false' \
  --message-format short >"$out/release-guard.log" 2>&1; then
  echo "FAIL: the e2e feature compiled without debug assertions" >&2
  exit 1
fi
if ! grep -q 'the e2e feature cannot be enabled in a release build' "$out/release-guard.log"; then
  cat "$out/release-guard.log" >&2
  exit 1
fi
echo "pass: the e2e feature refuses a release build"

# The dev profile: ade-core refuses test-loopback in a release build. The window still embeds
# ui/dist, since ade-desktop always enables Tauri's custom-protocol feature.
built=$SECONDS
cargo build --locked -p ade-desktop -p ade-core \
  --features ade-desktop/e2e,ade-core/test-loopback --target-dir "$target"
echo "Build took $((SECONDS - built)) s"
desktop="$target/debug/ade-desktop"
core="$target/debug/ade-core"

work=$(mktemp -d "${TMPDIR:-/tmp}/ade-e2e.XXXXXX")
root="$work/root"
home="$work/home"
projects="$home/project"
suffix="e2e$$"
core_pid=
weston_pid=

stop_weston() {
  if [[ -n $weston_pid ]]; then
    kill "$weston_pid" 2>/dev/null || true
    wait "$weston_pid" 2>/dev/null || true
    weston_pid=
  fi
}

cleanup() {
  stop_weston
  if [[ -n $core_pid ]]; then
    # The core's ordered stop takes at most 35 s (platform.md 3.2).
    kill -TERM "$core_pid" 2>/dev/null || true
    for ((i = 0; i < 400; i++)); do
      kill -0 "$core_pid" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL "$core_pid" 2>/dev/null || true
    wait "$core_pid" 2>/dev/null || true
  fi
  cp "$root"/logs/*.log "$out/" 2>/dev/null || true
  rm -rf -- "$work"
  if [[ -n ${ADE_E2E_BREAK:-} ]]; then
    git apply -R "$ADE_E2E_BREAK"
    node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
  fi
}
trap cleanup EXIT

# Two repositories the first-run hint lists, and a plain folder it must not.
mkdir -p "$projects/notes" "$home/.config"
for name in alpha beta; do
  git init -q -b main "$projects/$name"
  git -C "$projects/$name" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
    commit -q --allow-empty -m "Start $name"
done
# Replay GitHub responses at the CLI boundary. Alpha checks out main and has a
# different default branch, with recorded workflow runs for both branches.
default_branch=team/ci-overview
git -C "$projects/alpha" branch "$default_branch"
git -C "$projects/alpha" remote add origin https://github.com/example-org/sample-app.git
git -C "$projects/alpha" update-ref "refs/remotes/origin/$default_branch" HEAD
git -C "$projects/alpha" symbolic-ref refs/remotes/origin/HEAD "refs/remotes/origin/$default_branch"
mkdir -p "$home/bin" "$home/recording"
cp "$repo"/crates/ade-core/tests/fixtures/project-ci/*.json "$home/recording/"
cat >"$home/bin/gh" <<'SH'
#!/bin/sh
case "$*" in
  'auth token --hostname github.com') printf '%s\n' replay ;;
  'api --hostname github.com --method GET repos/example-org/sample-app/actions/runs '*)
    [ "${GH_TOKEN:-}" = replay ] || exit 1
    case " $* " in
      *' branch=main '*) cat "$HOME/recording/main.json" ;;
      *' branch=team/ci-overview '*) cat "$HOME/recording/current.json" ;;
      *) exit 1 ;;
    esac ;;
  *) exit 1 ;;
esac
SH
chmod 700 "$home/bin/gh"
# The core probes a login shell, which can reset the inherited PATH.
printf '%s\n' 'export PATH="$HOME/bin:$PATH"' >"$home/.bash_profile"
export PATH="$home/bin:$PATH"
install -d -m 0700 "$root" "$root/config"
printf 'config_version = 1\nprojects_root = "%s"\n' "$projects" >"$root/config/config.toml"

# Nothing here may reach the runner's own session: no user bus, scratch home and runtime.
unset DBUS_SESSION_BUS_ADDRESS GH_CONFIG_DIR GH_TOKEN GITHUB_TOKEN
export HOME="$home" XDG_CONFIG_HOME="$home/.config" XDG_CACHE_HOME="$work/cache" \
  XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/runtime"
install -d -m 0700 "$XDG_RUNTIME_DIR"

"$core" --service --test-loopback "$root/port.json" --test-origin http://127.0.0.1 \
  --test-root "$root" --test-instance "$suffix" >"$out/core-stdout.log" 2>&1 &
core_pid=$!
for ((i = 0; i < 300; i++)); do
  [[ ! -s $root/port.json ]] || break
  if ! kill -0 "$core_pid" 2>/dev/null; then
    echo "The test core exited before it served" >&2
    cat "$out/core-stdout.log" >&2
    exit 1
  fi
  sleep 0.1
done
[[ -s $root/port.json ]] || { echo "The test core did not serve within 30 s" >&2; exit 1; }

export ADE_E2E_ROOT="$root" ADE_E2E_INSTANCE="$suffix" ADE_E2E_OUT="$out" \
  ADE_E2E_SCRIPT="$repo/ui/e2e/desktop/real-core.js"
status=0

# One window run; the scenario reports through stdout.
window() {
  local log=$1 run=0 started=$SECONDS
  shift
  # A passing run takes well under a minute; the scenario bounds every wait and ends at its
  # first failure, so this limit only catches a window that never starts the scenario.
  timeout --kill-after=5s 120s "$@" >"$log" 2>&1 || run=$?
  grep '^ADE_E2E ' "$log" || true
  echo "Window run took $((SECONDS - started)) s"
  if ! grep -q '^ADE_E2E finished failures=0$' "$log" || ((run != 0)); then
    echo "Desktop e2e run failed (exit $run); see $log" >&2
    tail -n 40 "$log" >&2
    status=1
  fi
}

# Headless Weston with the kiosk shell: the window fills the output, so the output size is the
# window size, and --debug lets weston-screenshooter capture it.
start_weston() {
  local width=$1 height=$2 socket=$3 shell
  for shell in kiosk kiosk-shell.so; do
    weston --backend=headless --renderer=pixman --shell="$shell" --socket="$socket" \
      --width="$width" --height="$height" --no-config --idle-time=0 --debug \
      >"$out/weston-$width.log" 2>&1 &
    weston_pid=$!
    for ((i = 0; i < 50; i++)); do
      [[ ! -S $XDG_RUNTIME_DIR/$socket ]] || return 0
      kill -0 "$weston_pid" 2>/dev/null || break
      sleep 0.1
    done
    stop_weston
  done
  return 1
}

if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null &&
  start_weston 1440 900 ade-e2e-wide; then
  echo "Desktop e2e at 1440x900 under headless Weston"
  ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" window "$out/desktop-1440.log" \
    env -u DISPLAY WAYLAND_DISPLAY=ade-e2e-wide GDK_BACKEND=wayland "$desktop"
  stop_weston
  # The phone run reads what the wide run made; after a failure it would only fail again.
  # Before it, Git adds a checkout outside ADE and outside the projects folder: the phone run
  # checks that opening the Worktree tab finds it (worktree.list) and removes it as external.
  if ((status == 0)); then
    git -C "$projects/alpha" worktree add -q -b outside "$work/elsewhere/outside" HEAD
  fi
  if ((status != 0)); then
    echo "Skipping the 390x844 run after the 1440x900 failure"
  elif start_weston 390 844 ade-e2e-phone; then
    echo "Desktop e2e at 390x844 under headless Weston"
    ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" window "$out/desktop-390.log" \
      env -u DISPLAY WAYLAND_DISPLAY=ade-e2e-phone GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start at 390x844" >&2
    status=1
  fi
else
  echo "Headless Weston unavailable; desktop e2e under Xvfb without screenshots"
  window "$out/desktop-xvfb.log" \
    xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
    env -u WAYLAND_DISPLAY GDK_BACKEND=x11 "$desktop"
  if ((status == 0)); then
    reopen="$work/reopen.js"
    {
      printf '%s\n' 'globalThis.ADE_E2E_REOPEN_ONLY = true;'
      cat "$ADE_E2E_SCRIPT"
    } >"$reopen"
    ADE_E2E_SCRIPT="$reopen" window "$out/desktop-xvfb-reopened.log" \
      xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
      env -u WAYLAND_DISPLAY GDK_BACKEND=x11 "$desktop"
  fi
fi
exit "$status"
