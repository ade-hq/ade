#!/usr/bin/env bash
# The desktop window on a real core (ADE-10o). Builds the window with the `e2e` feature and the
# core with the test loopback, makes two scratch repositories under a scratch projects folder,
# starts the core under a test root (`root_override`, `instance_suffix`), then runs the window:
# under headless Weston's kiosk shell at 1440x900 and 800x600, with screenshots, or under Xvfb at
# the default size without them. The checks run inside the window (ui/e2e/desktop/real-core.js)
# and print `ADE_E2E pass|fail <check>`; any failure fails this script. A last window run turns on
# browser access on the home network (ADE-26) while Playwright's Chromium, started beside it as a
# second device (ui/e2e-lan), pairs with the code the window shows and is disconnected again.
#
# Each window starts with a system locale and no saved language choice (ADE-19): the Russian
# scenario with LANG=ru_RU.UTF-8, then a short English run with LANG=th_TH.UTF-8, a language ADE
# has no catalog for, at 800x600, and a short run at 800x600 with Russian messages and an English
# LC_CTYPE, which WebKit's own language follows, so only the locale the desktop passes makes that
# window Russian. The two locale runs read nothing the others made and run after a failure too.
#
# ADE_E2E_BREAK=<patch> applies one deliberate break to the source tree for this run and reverts
# it afterwards, to show a check going red.
# Hosted CI runs the scenarios and display pass in separate jobs. With no argument, the runner
# keeps its combined entry point and includes the display pass on GitHub Actions.
# The CI phases share one checkout and target directory, with separate time limits for the
# release guard, build, and window runs.
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

suite=${1:-all}
phase=${2:-combined}
if (($# > 2)) || [[ $suite != all && $suite != scenarios && $suite != display ]] ||
  [[ $phase != combined && $phase != release-guard && $phase != prepare && $phase != run-prepared ]]; then
  echo "Usage: $0 [all|scenarios|display] [combined|release-guard|prepare|run-prepared]" >&2
  exit 2
fi

repo=$PWD
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
out="$repo/artifacts/desktop-e2e"
if [[ $phase == combined ]]; then
  rm -rf -- "$out"
fi
mkdir -p "$out"

if [[ -n ${ADE_E2E_BREAK:-} ]]; then
  if [[ $phase != combined ]]; then
    echo "ADE_E2E_BREAK requires the combined desktop run" >&2
    exit 2
  fi
  git apply "$ADE_E2E_BREAK"
  trap 'git apply -R "$ADE_E2E_BREAK"; node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn' EXIT
  node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
fi

# The e2e feature must refuse a build without debug assertions, as ade-core's test-loopback does:
# checking ade-desktop alone without them stands in for a release build.
if [[ $phase == release-guard || ( $phase == combined && $suite != display ) ]]; then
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
  if [[ $phase == release-guard ]]; then exit 0; fi
fi

# The dev profile: ade-core refuses test-loopback in a release build. The window still embeds
# ui/dist, since ade-desktop always enables Tauri's custom-protocol feature.
if [[ $phase != run-prepared ]]; then
  built=$SECONDS
  cargo build --locked -p ade-desktop -p ade-core \
    --features ade-desktop/e2e,ade-core/test-loopback,ade-core/sandbox --target-dir "$target"
  echo "Build took $((SECONDS - built)) s"
  if [[ $phase == prepare ]]; then exit 0; fi
fi
desktop="$target/debug/ade-desktop"
core="$target/debug/ade-core"
if [[ ! -x $desktop || ! -x $core ]]; then
  echo "FAIL: prepared desktop and core executables are missing from $target/debug" >&2
  exit 1
fi

# The LAN run's browser uses the runner's own Podman store and session, which the scratch HOME and
# XDG directories set below would hide from it.
browser_env=(-u XDG_CONFIG_HOME -u XDG_CACHE_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME
  -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS "HOME=$HOME" "PATH=$PATH")
for name in XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_RUNTIME_DIR \
  DBUS_SESSION_BUS_ADDRESS; do
  [[ -z ${!name:-} ]] || browser_env+=("$name=${!name}")
done

work=$(mktemp -d "${TMPDIR:-/tmp}/ade-e2e.XXXXXX")
root="$work/root"
home="$work/home"
projects="$home/project"
suffix="e2e$$"
core_pid=
weston_pid=
browser_pid=
fixture_pid=

stop_weston() {
  if [[ -n $weston_pid ]]; then
    kill "$weston_pid" 2>/dev/null || true
    wait "$weston_pid" 2>/dev/null || true
    weston_pid=
  fi
}

cleanup() {
  stop_weston
  if [[ -n ${autostart_unit_path:-} && -f $autostart_unit_path ]]; then
    autostart_systemctl disable --runtime "$autostart_unit" 2>/dev/null || true
    autostart_systemctl stop "$autostart_unit" 2>/dev/null || true
    rm -f -- "$autostart_unit_path"
    autostart_systemctl daemon-reload 2>/dev/null || true
  fi
  if [[ -n $fixture_pid ]]; then
    kill "$fixture_pid" 2>/dev/null || true
    wait "$fixture_pid" 2>/dev/null || true
  fi
  if [[ -n $browser_pid ]]; then
    kill "$browser_pid" 2>/dev/null || true
    wait "$browser_pid" 2>/dev/null || true
  fi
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
  # ADE-171: the task path run's core, its roles and its driver.
  if [[ -n ${tasks_driver_pid:-} ]]; then
    kill "$tasks_driver_pid" 2>/dev/null || true
    wait "$tasks_driver_pid" 2>/dev/null || true
  fi
  if [[ -n ${tasks_core_pid:-} ]]; then
    kill -TERM "$tasks_core_pid" 2>/dev/null || true
    for ((i = 0; i < 400; i++)); do
      kill -0 "$tasks_core_pid" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL "$tasks_core_pid" 2>/dev/null || true
    wait "$tasks_core_pid" 2>/dev/null || true
  fi
  if [[ -n ${tasks_scope:-} ]]; then
    XDG_RUNTIME_DIR="$user_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" \
      systemctl --user stop "$tasks_scope.scope" 2>/dev/null || true
  fi
  if [[ -n ${tasks_root:-} ]]; then
    cp "$tasks_root"/logs/*.log "$out/tasks/" 2>/dev/null || true
  fi
  rm -rf -- "$work"
  if [[ -n ${ADE_E2E_BREAK:-} ]]; then
    git apply -R "$ADE_E2E_BREAK"
    node node_modules/vite/bin/vite.js build --config ui/vite.config.ts --logLevel warn
  fi
}
trap cleanup EXIT

# Two repositories the first-run hint lists, and a plain folder it must not.
# The second projects folder is the one selected in Settings during the window runs.
mkdir -p "$projects/notes" "${projects}-second/gamma" "$home/.config"
for name in alpha beta; do
  git init -q -b main "$projects/$name"
  git -C "$projects/$name" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
    commit -q --allow-empty -m "Start $name"
done
git init -q -b main "${projects}-second/gamma"
# Both the ADE-created and external worktrees share this repository-local ignore rule.
printf '.env\n' >"$projects/alpha/.git/info/exclude"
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
  'api --hostname github.com --method GET '*repos/example-org/ade-display-pass/*)
    [ "${GH_TOKEN:-}" = replay ] || exit 1
    for arg do case "$arg" in repos/example-org/ade-display-pass/*) endpoint=$arg; break ;; esac; done
    case "$endpoint" in
      */commits/*/check-runs\?*)
        head=${endpoint#*/commits/}
        head=${head%%/*}
        file="$HOME/recording/display-pass/$head.json"
        if [ -f "$file" ]; then cat "$file"; else printf '[{"check_runs":[]}]\n'; fi ;;
      */actions/jobs/*|*/actions/runs/*)
        kind=${endpoint%/*}
        file="$HOME/recording/display-pass/${kind##*/}-${endpoint##*/}.json"
        [ -f "$file" ] && cat "$file" ;;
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
# The pairing panel's step starts the core's remote endpoint (ADE-43a). Its relay is a loopback
# port in our range where nothing listens: the endpoint keeps trying it and never leaves the runner.
# A plain http relay needs the app on loopback too (core IPC 4.8); nothing serves that port either.
printf 'config_version = 1\nprojects_root = "%s"\nrelay_url = "%s"\napp_url = "%s"\n' \
  "$projects" "http://127.0.0.1:47399" "http://127.0.0.1:47398" >"$root/config/config.toml"

# Nothing here may reach the runner's own session: no user bus, scratch home and runtime.
unset DBUS_SESSION_BUS_ADDRESS GH_CONFIG_DIR GH_TOKEN GITHUB_TOKEN
export HOME="$home" XDG_CONFIG_HOME="$home/.config" XDG_CACHE_HOME="$work/cache" \
  XDG_DATA_HOME="$work/data" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/runtime"
install -d -m 0700 "$XDG_RUNTIME_DIR"
user_runtime="/run/user/$(id -u)"
scratch_runtime=$XDG_RUNTIME_DIR

# Keep the agent fixture on the scratch core's PATH without using a real account.
# ADE-65: it answers the version and sign-in probes, and a role launch (its session flag) hands
# over to the stand-in that reports through ADE's hooks.
cat >"$home/bin/claude" <<EOF
#!/bin/sh
[ "\$1" = --version ] && { echo '2.1.340 (Claude Code)'; exit 0; }
# ADE-721: before the sign-in the core asks for the limits. The accounts of the display pass have
# room; in every other folder nobody is signed in, and what auth status says below decides.
[ "\$1" = --safe-mode ] && {
  said=nobody
  [ ! -e "\$CLAUDE_CONFIG_DIR/.ade-display-pass-account" ] || said=good
  exec "$(command -v node)" "$repo/ui/e2e-phone/claude-question.mjs" "\$said"
}
# ADE-114: ade-e2e-signed-out answers signed out (exit 1) and wins when both markers are present.
# ade-e2e-signed-in answers signed in (exit 0), as on the display pass. Both name the given folder.
# Without either marker or the display pass marker the stand-in gives no answer.
[ "\$1 \$2" = "auth status" ] && {
  if [ -e "\$CLAUDE_CONFIG_DIR/ade-e2e-signed-out" ]; then
    printf '{"authMethod":"none","configDirectory":"%s"}\n' "\$CLAUDE_CONFIG_DIR"
    exit 1
  fi
  if [ -e "\$CLAUDE_CONFIG_DIR/ade-e2e-signed-in" ] || [ -e "\$CLAUDE_CONFIG_DIR/.ade-display-pass-account" ]; then
    printf '{"authMethod":"claude.ai","configDirectory":"%s"}\n' "\$CLAUDE_CONFIG_DIR"
    exit 0
  fi
  exit 0
}
for arg do case "\$arg" in --session-id|--resume)
  if [ -f "\$PWD/.git/ade-e2e-keys" ]; then
    exec "$(command -v node)" "$work/keys-program.mjs" "$out/lan/keys-role" "\$@"
  fi
  if [ -f "\$PWD/.git/display-pass-replay.json" ]; then
    export ADE_REPLAY_SCENARIO="\$PWD/.git/display-pass-replay.json"
    exec "$target/debug/ade-replay" "\$@"
  fi
  exec "$(command -v node)" "$repo/ui/e2e-phone/fake-claude.mjs" "\$@"
  ;;
esac; done
EOF
cat >>"$home/bin/claude" <<'EOF'
printf 'ADE18-CLAUDE-%s-%s\n' "${PWD##*/}" "$ADE_GENERATION"
remembered=
while IFS= read -r line; do
  case "$line" in
    remember) remembered=yes; printf 'ADE18-REMEMBERED\n' ;;
    prove) printf 'ADE18-SAME-%s\n' "$remembered" ;;
    capture-enter)
      saved=$(stty -g)
      stty raw -echo
      printf 'ADE36-claude-enter-ready\r\n'
      bytes=$(timeout --foreground 3s dd bs=1 count=2 status=none | od -An -v -tx1)
      stty "$saved"
      printf 'ADE36-claude-enter:%s:end\n' "$bytes"
      ;;
    capture-link)
      saved=$(stty -g)
      stty raw -echo
      printf '\033[?1049h\033[H\033[?1002h\033[?1006h%s\r\n' 'https://example.invalid/ade-1210'
      if capture=$(timeout --foreground 5s bash -c 'IFS= read -r -d x bytes && printf "%s" "$bytes"'); then
        bytes=$(printf '%s' "$capture" | od -An -v -tx1 -w80)
      else
        bytes=timeout
      fi
      printf '\033[?1006l\033[?1002l\033[?1049l'
      stty "$saved"
      printf 'ADE1210-bytes:%s:end\n' "$bytes"
      ;;
    exit) exit 0 ;;
  esac
done
EOF
# Codex resolves on PATH but fails before starting. Record the system opener's URL
# instead of sending the test runner to the vendor's site.
printf '#!%s\n' "$work/missing-interpreter" >"$home/bin/codex"
cat >"$home/bin/xdg-open" <<'EOF'
#!/bin/sh
case "${1-}" in
  https://example.invalid/ade-1210)
    printf '%s\n' "$@" >>"$ADE_E2E_OUT/terminal-address-open.log" ;;
  *) printf '%s\n' "$@" >>"$ADE_E2E_OUT/browser-open.log" ;;
esac
EOF
: >"$out/terminal-address-open.log"
cat >"$home/bin/code" <<'EOF'
#!/bin/sh
name=${1##*/}
case "$name" in
  alpha | e2e-task)
    printf '%s\0' "$@" >"$ADE_E2E_OUT/open-ide-$name.log"
    ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$home/bin/claude" "$home/bin/codex" "$home/bin/xdg-open" "$home/bin/code"

export ADE_E2E_ROOT="$root" ADE_E2E_INSTANCE="$suffix" ADE_E2E_OUT="$out" \
  ADE_E2E_SCRIPT="$repo/ui/e2e/desktop/real-core.js"
status=0

# The locale each window starts with; nothing else from the runner's locale reaches it.
russian=(-u LANGUAGE -u LC_ALL -u LC_MESSAGES -u LC_CTYPE LANG=ru_RU.UTF-8)
other=(-u LANGUAGE -u LC_ALL -u LC_MESSAGES -u LC_CTYPE LANG=th_TH.UTF-8)
messages=(-u LANGUAGE -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 LC_MESSAGES=ru_RU.UTF-8)
english="$work/english.js"
{
  printf '%s\n' 'globalThis.ADE_E2E_LANGUAGE = "en";'
  cat "$ADE_E2E_SCRIPT"
} >"$english"
messages_scenario="$work/messages.js"
{
  printf '%s\n' 'globalThis.ADE_E2E_MESSAGES = true;'
  cat "$ADE_E2E_SCRIPT"
} >"$messages_scenario"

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

check_install_link() {
  ((status == 0)) || return 0
  for ((i = 0; i < 30; i++)); do
    if [[ -s $out/browser-open.log ]]; then break; fi
    sleep 0.1
  done
  if [[ -f $out/browser-open.log ]] &&
    [[ $(<"$out/browser-open.log") == https://learn.chatgpt.com/docs/codex/cli ]]; then
    echo 'pass: the installation link reached the system URL opener'
  else
    echo 'FAIL: the installation link did not reach the system URL opener' >&2
    status=1
  fi
}

check_terminal_address_open() {
  ((status == 0)) || return 0
  if cmp -s "$out/terminal-address-open.log" <(printf '%s\n' 'https://example.invalid/ade-1210'); then
    echo 'pass: the terminal address reached the system URL opener once'
  else
    echo 'FAIL: expected exactly one terminal address in the system URL opener log' >&2
    status=1
  fi
}

check_editor_launches() {
  if cmp -s "$out/open-ide-alpha.log" <(printf '%s\0' "$projects/alpha") &&
    cmp -s "$out/open-ide-e2e-task.log" <(printf '%s\0' "$projects/.worktrees/alpha/e2e-task"); then
    echo 'pass: the editor received one folder argument per launch'
  else
    echo 'FAIL: the stand-in editor did not record the project and worktree folders' >&2
    status=1
  fi
}

# The wide window requests these changes after the core reports each new
# checkout ready. The notes keep filesystem setup out of terminal rendering.
wait_for_fixture_request() {
  local note=$1
  for ((i = 0; i < 1200; i++)); do
    [[ -f $out/lan/$note ]] && return 0
    sleep 0.1
  done
  echo "Timed out waiting for the window's $note request" >&2
  return 1
}

worktree_fixtures() {
  local checkout="$projects/.worktrees/alpha/e2e-task"
  wait_for_fixture_request ade37-add-ignored
  printf 'ignored fixture\n' >"$checkout/.env"
  git -C "$checkout" check-ignore -q -- .env
  printf 'ok\n' >"$out/lan/ade37-ignored"

  wait_for_fixture_request ade37-advance
  git -C "$checkout" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
    commit --allow-empty -qm 'Advance the test branch'
  # Let the core remove the checkout with either checkbox choice. The branch
  # has advanced from its creation base and is now part of the default branch.
  git -C "$projects/alpha" branch -f "$default_branch" e2e-task
  printf 'ok\n' >"$out/lan/ade37-advanced"
}

finish_worktree_fixtures() {
  if ((status != 0)); then
    kill "$fixture_pid" 2>/dev/null || true
  fi
  if ! wait "$fixture_pid" && ((status == 0)); then
    echo "Worktree fixture setup failed" >&2
    tail -n 20 "$out/worktree-fixtures.log" >&2
    status=1
  fi
  fixture_pid=
}

# Headless Weston with the kiosk shell: the window fills the output, so the output size is the
# window size, and --debug lets weston-screenshooter capture it.
start_weston() {
  local width=$1 height=$2 socket=$3 shell
  for shell in kiosk kiosk-shell.so; do
    weston --backend=headless --renderer=pixman --shell="$shell" --socket="$socket" \
      --width="$width" --height="$height" --no-config --idle-time=0 --debug \
      >"$out/weston-${socket#ade-e2e-}.log" 2>&1 &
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

if [[ $suite == display || ( $suite == all && ${GITHUB_ACTIONS:-} == true ) ]]; then
  source "$repo/ui/e2e/desktop/display-pass.sh"
fi
if [[ $suite == display ]]; then
  display_pass || status=1
  exit "$status"
fi

# ADE-114: each creation waits after its registration until `$pause/after_register.go` exists
# (ADE_TEST_CREATE_FAULT of the test-loopback build). The file is there except while the
# refused-start run below needs the wait.
pause="$work/create-pause"
mkdir -p "$pause"
: >"$pause/after_register.go"
ADE_TEST_CREATE_FAULT="after_register=pause:$pause" \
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

# The LAN run: the window's part is real-core.js with ADE_E2E_LAN, the browser's ui/e2e-lan. They
# meet through notes in $out/lan, and each bounds its own waits.
lan_script="$work/lan.js"
# ADE-130: the window turns browser access on at a port that is free when the LAN run starts, not
# at a fixed one: a shared runner can hold any fixed port («Порт ... занят другой программой»).
# The port is the one the kernel hands out for a bind to port 0 on every address, the listener's
# own scope; it is asked for just before the LAN window, which gets it as ADE_E2E_LAN_PORT.
free_lan_port() {
  node -e '
    const server = require("node:net").createServer();
    server.on("error", (error) => { console.error(error.message); process.exit(1); });
    server.listen(0, "0.0.0.0", () => {
      const { port } = server.address();
      server.close(() => console.log(port));
    });
  '
}
write_lan_script() {
  local port
  port=$(free_lan_port)
  if [[ ! $port =~ ^[0-9]+$ ]] || ((port < 1024 || port > 65535)); then
    echo "No free port for the LAN run: '$port'" >&2
    return 1
  fi
  echo "The LAN run uses port $port"
  {
    printf '%s\n' 'globalThis.ADE_E2E_LAN = true;'
    printf 'globalThis.ADE_E2E_LAN_PORT = %s;\n' "$port"
    cat "$ADE_E2E_SCRIPT"
  } >"$lan_script"
}

start_browser() {
  mkdir -p "$out/lan"
  # Always the pinned Playwright container, whatever the calling job sets: the host network it
  # needs exists only on that path, and the desktop job does not set ADE_PLAYWRIGHT_CONTAINER.
  env "${browser_env[@]}" ADE_PLAYWRIGHT_CONTAINER=1 ADE_PLAYWRIGHT_NETWORK=host \
    ADE_PLAYWRIGHT_CONFIG=ui/e2e-lan/playwright.config.ts \
    timeout --kill-after=10s 270s bash scripts/browser-e2e.sh >"$out/lan-browser.log" 2>&1 &
  browser_pid=$!
}

finish_browser() {
  local run=0
  # After a failure the window never writes the notes the browser waits for: stop it instead.
  if ((status != 0)); then
    kill "$browser_pid" 2>/dev/null || true
  fi
  wait "$browser_pid" || run=$?
  browser_pid=
  grep -E '(passed|failed|flaky)' "$out/lan-browser.log" || true
  if ((run != 0)); then
    echo "LAN browser run ended with exit $run; see $out/lan-browser.log" >&2
    tail -n 40 "$out/lan-browser.log" >&2
    status=1
  fi
}

# The browser starts now, beside the first window runs, so that its container and Chromium are up
# by the time the LAN run's window shows the code it waits for.
start_browser
worktree_fixtures >"$out/worktree-fixtures.log" 2>&1 &
fixture_pid=$!

if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null &&
  start_weston 1440 900 ade-e2e-wide; then
  echo "Desktop e2e at 1440x900 under headless Weston"
  ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" window "$out/desktop-1440.log" \
    env -u DISPLAY "${russian[@]}" WAYLAND_DISPLAY=ade-e2e-wide GDK_BACKEND=wayland "$desktop"
  finish_worktree_fixtures
  check_install_link
  check_terminal_address_open
  check_editor_launches
  stop_weston
  # The 800px run reads what the wide run made; after a failure it would only fail again.
  # Before it, Git adds a checkout outside ADE and outside the projects folder: the 800px run
  # checks that opening the Worktree tab finds it (worktree.list) and removes it as external.
  if ((status == 0)); then
    git -C "$projects/alpha" worktree add -q -b outside "$work/elsewhere/outside" HEAD
    printf 'ignored fixture\n' >"$work/elsewhere/outside/.env"
  fi
  if ((status != 0)); then
    echo "Skipping the 800x600 run after the 1440x900 failure"
  elif start_weston 800 600 ade-e2e-small; then
    small="$work/small.js"
    {
      printf '%s\n' 'globalThis.ADE_E2E_REOPEN_PROJECTS = true;'
      cat "$ADE_E2E_SCRIPT"
    } >"$small"
    echo "Desktop e2e at 800x600 under headless Weston"
    ADE_E2E_SCRIPT="$small" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/desktop-800.log" \
      env -u DISPLAY "${russian[@]}" WAYLAND_DISPLAY=ade-e2e-small GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start at 800x600" >&2
    status=1
  fi
  if start_weston 800 600 ade-e2e-english; then
    echo "Desktop e2e in English at 800x600 under headless Weston"
    ADE_E2E_SCRIPT="$english" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/desktop-800-en.log" \
      env -u DISPLAY "${other[@]}" WAYLAND_DISPLAY=ade-e2e-english GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start at 800x600" >&2
    status=1
  fi
  if start_weston 800 600 ade-e2e-messages; then
    echo "Desktop e2e with Russian messages and an English LC_CTYPE at 800x600 under headless Weston"
    ADE_E2E_SCRIPT="$messages_scenario" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/desktop-800-messages.log" \
      env -u DISPLAY "${messages[@]}" WAYLAND_DISPLAY=ade-e2e-messages GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start at 800x600" >&2
    status=1
  fi
  if ((status != 0)); then
    echo "Skipping the LAN run after an earlier failure"
  elif start_weston 1440 900 ade-e2e-lan; then
    echo "Desktop e2e LAN run at 1440x900 under headless Weston"
    write_lan_script
    ADE_E2E_SCRIPT="$lan_script" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/desktop-lan.log" \
      env -u DISPLAY "${russian[@]}" WAYLAND_DISPLAY=ade-e2e-lan GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for the LAN run" >&2
    status=1
  fi
else
  echo "Headless Weston unavailable; desktop e2e under Xvfb without screenshots"
  window "$out/desktop-xvfb.log" \
    xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  finish_worktree_fixtures
  check_install_link
  check_terminal_address_open
  check_editor_launches
  ADE_E2E_SCRIPT="$english" window "$out/desktop-xvfb-en.log" \
    xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
    env -u WAYLAND_DISPLAY "${other[@]}" GDK_BACKEND=x11 "$desktop"
  ADE_E2E_SCRIPT="$messages_scenario" window "$out/desktop-xvfb-messages.log" \
    xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
    env -u WAYLAND_DISPLAY "${messages[@]}" GDK_BACKEND=x11 "$desktop"
  if ((status == 0)); then
    reopen="$work/reopen.js"
    {
      printf '%s\n' 'globalThis.ADE_E2E_REOPEN_ONLY = true;'
      cat "$ADE_E2E_SCRIPT"
    } >"$reopen"
    ADE_E2E_SCRIPT="$reopen" window "$out/desktop-xvfb-reopened.log" \
      xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
      env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  fi
  if ((status == 0)); then
    write_lan_script
    ADE_E2E_SCRIPT="$lan_script" window "$out/desktop-xvfb-lan.log" \
      xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24' \
      env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  fi
fi
finish_browser

# The sandbox runs are independent of the alpha/beta scenarios and of each other.
sandbox="$work/sandbox.js"
{
  printf '%s\n' 'globalThis.ADE_E2E_SANDBOX = true;'
  cat "$ADE_E2E_SCRIPT"
} >"$sandbox"
for width in 1440 800; do
  height=900
  [[ $width != 800 ]] || height=600
  if ! command -v weston >/dev/null || ! command -v weston-screenshooter >/dev/null; then
    ADE_E2E_SCRIPT="$sandbox" window "$out/sandbox-$width.log" \
      xvfb-run --auto-servernum --server-args="-screen 0 ${width}x${height}x24" \
      env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  elif start_weston "$width" "$height" "ade-e2e-sandbox-$width"; then
    ADE_E2E_SCRIPT="$sandbox" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/sandbox-$width.log" env -u DISPLAY "${russian[@]}" \
      WAYLAND_DISPLAY="ade-e2e-sandbox-$width" GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for the sandbox at ${width}px" >&2
    status=1
  fi
done

# ADE-65: single-agent mode in the window. Beta, which the wide run added, gets its agent from one
# button on «Обзор». A role launch needs an account, so the core gets one Claude Code account first.
if ((status != 0)); then
  echo "Skipping the single-agent run after an earlier failure"
else
  # ADE-114 keeps the account's folder: the refused-start run signs it out there.
  claude_home=$(node --input-type=module -e '
    const { writeFileSync } = await import("node:fs");
    const { ownerRequest } = await import(process.argv[1]);
    const { account } = await ownerRequest(process.argv[2], "http://127.0.0.1", "account.create", {
      client: "claude_code",
      label: "Claude рабочий",
      kind: "subscription",
      make_default: true,
    }, ["accounts"]);
    writeFileSync(process.argv[3], account.id);
    console.log(account.home.canonical_path);
  ' "$repo/ui/e2e-phone/core.mjs" "$root/port.json" "$work/claude-account")
  # Only this window uses a responding Codex. The installation test still
  # exercises the missing interpreter. Record only a real app-server quota read.
  mkdir -p "$out/lan"
  rm -f "$out/lan/limits-armed" "$out/lan/limits-read"
  mv "$home/bin/codex" "$work/codex-missing"
  cat >"$home/bin/codex" <<EOF
#!/bin/sh
[ "\$1" = app-server ] || exit 1
IFS= read -r init || exit 1
printf '%s\n' '{"id":0,"result":{}}'
IFS= read -r initialized || exit 1
IFS= read -r request || exit 1
case "\$request" in
  *'"method":"account/rateLimits/read"'*)
    [ -f "$out/lan/limits-armed" ] || exit 1
    printf '%s\n' read >"$out/lan/limits-read"
    printf '%s\n' '{"id":1,"result":{}}'
    ;;
esac
EOF
  chmod +x "$home/bin/codex"
  single="$work/single.js"
  {
    printf '%s\n' 'globalThis.ADE_E2E_SINGLE = true;'
    cat "$ADE_E2E_SCRIPT"
  } >"$single"
  if ! command -v weston >/dev/null || ! command -v weston-screenshooter >/dev/null; then
    ADE_E2E_SCRIPT="$single" window "$out/single-agent-1440.log" \
      xvfb-run --auto-servernum --server-args="-screen 0 1440x900x24" \
      env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  elif start_weston 1440 900 ade-e2e-single; then
    ADE_E2E_SCRIPT="$single" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/single-agent-1440.log" env -u DISPLAY "${russian[@]}" \
      WAYLAND_DISPLAY=ade-e2e-single GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for the single-agent run" >&2
    status=1
  fi
  mv "$work/codex-missing" "$home/bin/codex"
fi

# ADE-459: real key presses in the terminal, through X, in the layouts "us,ru". A key event a script
# makes carries whatever key code the script gives it; a pressed key carries what WebKitGTK found.
# Weston takes no input from outside, so this window runs under Xvfb. The project has one role; its
# agent, and each program started by hand, is keys-program.mjs, which records the bytes it gets.
keys_window() {
  local script="$work/keys.js" project="$projects/keys"
  if ! command -v xdotool >/dev/null || ! command -v setxkbmap >/dev/null; then
    echo "FAIL: the key presses need xdotool and setxkbmap" >&2
    status=1
    return
  fi
  cat >"$work/keys-program.mjs" <<'PROGRAM'
// Stands in for a program in a tab: raw input, bracketed paste on, and every byte it receives goes
// to the file it was given, in hex. As a role it first reports its session, as Claude Code does.
import { execSync } from "node:child_process";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const [record, ...args] = process.argv.slice(2);
const settings = args.indexOf("--settings");
if (settings >= 0) {
  const { hooks } = JSON.parse(readFileSync(args[settings + 1], "utf8"));
  const session =
    args[args.findIndex((arg) => arg === "--session-id" || arg === "--resume") + 1];
  const home = process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude");
  const folder = process.cwd().replace(/[^A-Za-z0-9]/g, "-");
  execSync(hooks.SessionStart[0].hooks[0].command, {
    input: JSON.stringify({
      session_id: session,
      transcript_path: join(home, "projects", folder, `${session}.jsonl`),
      cwd: process.cwd(),
      hook_event_name: "SessionStart",
      source: "startup",
    }),
    stdio: ["pipe", "ignore", "inherit"],
  });
}
let received = "";
function save() {
  writeFileSync(`${record}.tmp`, received);
  renameSync(`${record}.tmp`, record);
}
process.stdin.setRawMode(true);
process.stdout.write("\x1b[?2004hADE459-word\r\n");
save();
process.stdin.on("data", (bytes) => {
  if (bytes.includes("ADE459-exit")) {
    process.stdout.write("\x1b[?2004l");
    process.exit(0);
  }
  received += bytes.toString("hex");
  save();
});
PROGRAM
  # Runs the window and presses the chords it asks for. xdotool takes the layout group from the key
  # symbol, so ctrl+Cyrillic_es is the C key with the Russian layout active.
  cat >"$work/keys-press.sh" <<'PRESS'
#!/usr/bin/env bash
notes=$1
shift
setxkbmap -layout us,ru || exit 1
"$@" &
app=$!
window=
next=1
while kill -0 "$app" 2>/dev/null; do
  if [[ -f $notes/keys-press-$next ]]; then
    if [[ -z $window ]]; then
      # Without a window manager nothing gives the window the keyboard.
      window=$(xdotool search --onlyvisible --name '^adehq$' | tail -n 1)
      xdotool windowfocus "$window"
      sleep 0.3
    fi
    xdotool key "$(<"$notes/keys-press-$next")" && : >"$notes/keys-pressed-$next"
    next=$((next + 1))
  fi
  sleep 0.05
done
wait "$app"
PRESS
  # The core knows a hand-started client by the name of its executable.
  mkdir -p "$work/hand" "$out/lan"
  ln "$(command -v node)" "$work/hand/claude" 2>/dev/null ||
    cp "$(command -v node)" "$work/hand/claude"
  git init -q -b main "$project"
  git -C "$project" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
    commit -q --allow-empty -m 'Start keys'
  : >"$project/.git/ade-e2e-keys"
  node --input-type=module -e '
    const { ownerRequest } = await import(process.argv[1]);
    const request = (op, args) =>
      ownerRequest(process.argv[2], "http://127.0.0.1", op, args, ["agents", "accounts"]);
    const { project } = await request("project.register", { path: process.argv[3], key: "keys" });
    await request("agent.start", {
      project_id: project.id,
      role: { key: "agent", title: "Агент" },
      client: "claude_code",
      account_id: process.argv[4],
      cwd: { kind: "project" },
    });
  ' "$repo/ui/e2e-phone/core.mjs" "$root/port.json" "$project" "$(<"$work/claude-account")"
  {
    printf 'globalThis.ADE_E2E_KEYS = { claude: "%s", node: "%s", program: "%s", notes: "%s" };\n' \
      "$work/hand/claude" "$(command -v node)" "$work/keys-program.mjs" "$out/lan"
    cat "$ADE_E2E_SCRIPT"
  } >"$script"
  ADE_E2E_SCRIPT="$script" window "$out/keys.log" \
    xvfb-run --auto-servernum --server-args='-screen 0 1440x900x24 -noreset' \
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 \
    bash "$work/keys-press.sh" "$out/lan" "$desktop"
}
if ((status != 0)); then
  echo "Skipping the key presses after an earlier failure"
else
  echo "Key presses in the terminal under Xvfb"
  keys_window
fi

# ADE-114: «Новый проект» on the real core at 1440 and 800, with a key per width and the account the
# single-agent run made. The window notes the folder the plan names; this checks that it holds
# `.git` with exactly one commit, by ADE's fallback identity (the scratch home sets none), carrying
# the creation's trailer (docs/contracts/projects.md 3).
check_new_project() {
  local note=$1 path count body who
  path=$(cat "$out/lan/new-project-$note" 2>/dev/null) || path=
  if [[ -z $path || ! -d $path/.git ]]; then
    echo "FAIL: new project $note: no repository at «$path»" >&2
    status=1
    return
  fi
  count=$(git -C "$path" rev-list --count HEAD)
  body=$(git -C "$path" log -1 --format=%B)
  who=$(git -C "$path" log -1 --format='%an <%ae> / %cn <%ce>')
  if ((count != 1)); then
    echo "FAIL: new project $note: $count commits" >&2
    status=1
  elif ! grep -Eq '^ADE-Create: [0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}$' <<<"$body"; then
    echo "FAIL: new project $note: no ADE-Create trailer in «$body»" >&2
    status=1
  elif [[ ! $who =~ ^ADE\ \<[^\>]+\.invalid\>\ /\ ADE\ \<[^\>]+\.invalid\>$ ]]; then
    echo "FAIL: new project $note: the first commit is by $who" >&2
    status=1
  else
    echo "pass: new project $note: one commit by ADE's identity with its trailer"
  fi
}
# One window of real-core.js with `$1` set first, at `$2` x `$3`, logged as `$4`.
new_project_window() {
  local flag=$1 width=$2 height=$3 name=$4 script="$work/$4.js"
  {
    printf '%s\n' "$flag"
    cat "$ADE_E2E_SCRIPT"
  } >"$script"
  if ! command -v weston >/dev/null || ! command -v weston-screenshooter >/dev/null; then
    ADE_E2E_SCRIPT="$script" window "$out/$name.log" \
      xvfb-run --auto-servernum --server-args="-screen 0 ${width}x${height}x24" \
      env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 "$desktop"
  elif start_weston "$width" "$height" "ade-e2e-$name"; then
    ADE_E2E_SCRIPT="$script" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/$name.log" env -u DISPLAY "${russian[@]}" \
      WAYLAND_DISPLAY="ade-e2e-$name" GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for $name" >&2
    status=1
  fi
}
if ((status != 0)); then
  echo "Skipping the new-project runs after an earlier failure"
else
  for width in 1440 800; do
    height=900
    [[ $width != 800 ]] || height=600
    new_project_window 'globalThis.ADE_E2E_NEW_PROJECT = true;' "$width" "$height" \
      "new-project-$width"
    check_new_project "$width"
  done
fi

# ADE-114: a start the core refuses after the «Да» (projects.md 7.3), on the real
# project.create_choose_account, project.create_cancel and project.creation_dismiss. While each of
# the two creations waits after its registration, the fixture reports the account signed out and
# the window has the core read it with «Проверить вход», so the PM's start is refused for that
# account. «Запасной» is the other account «Выбрать аккаунт» offers. One window chooses it, the
# next cancels the second creation and dismisses it; both folders keep their one commit.
# Between the two rounds the same account explicitly answers signed in on «Проверить вход».
await_file() {
  local i
  for ((i = 0; i < 1200; i++)); do
    [[ -e $1 ]] && return 0
    sleep 0.1
  done
  echo "No $1 within 120 s" >&2
  return 1
}
sign_out_rounds() {
  local round
  for round in 1 2; do
    await_file "$pause/after_register.reached" || return 1
    : >"$claude_home/ade-e2e-signed-out"
    : >"$out/lan/create-paused-$round"
    await_file "$out/lan/create-checked-$round" || return 1
    rm -f "$pause/after_register.reached"
    : >"$pause/after_register.go"
    ((round == 1)) || return 0
    await_file "$out/lan/create-again" || return 1
    rm -f "$claude_home/ade-e2e-signed-out" "$pause/after_register.go"
    : >"$claude_home/ade-e2e-signed-in"
    : >"$out/lan/create-armed"
  done
}
if ((status != 0)); then
  echo "Skipping the refused-start runs after an earlier failure"
elif [[ ! -d $claude_home ]]; then
  echo "FAIL: no folder for the account the single-agent run made («$claude_home»)" >&2
  status=1
else
  node --input-type=module -e '
    const { ownerRequest } = await import(process.argv[1]);
    await ownerRequest(process.argv[2], "http://127.0.0.1", "account.create", {
      client: "claude_code",
      label: "Запасной",
      kind: "subscription",
      make_default: false,
    }, ["accounts"]);
  ' "$repo/ui/e2e-phone/core.mjs" "$root/port.json"
  mkdir -p "$out/lan"
  rm -f "$pause/after_register.go" "$pause/after_register.reached"
  sign_out_rounds &
  rounds=$!
  new_project_window 'globalThis.ADE_E2E_NEW_PROJECT_FAILS = "choose";' 1440 900 \
    new-project-choose
  if ((status == 0)); then
    new_project_window 'globalThis.ADE_E2E_NEW_PROJECT_FAILS = "cancel";' 1440 900 \
      new-project-cancel
  fi
  if kill -0 "$rounds" 2>/dev/null; then
    kill "$rounds"
    wait "$rounds" 2>/dev/null
    echo "FAIL: the windows ended before both sign-out rounds" >&2
    status=1
  elif ! wait "$rounds"; then
    echo "FAIL: a sign-out round did not finish" >&2
    status=1
  fi
  rm -f "$claude_home/ade-e2e-signed-out" "$claude_home/ade-e2e-signed-in"
  : >"$pause/after_register.go"
  check_new_project e2e-choose
  check_new_project e2e-cancel
fi
# ADE-171 (tasks.md S3-T6): the task path on a real core, from the PM to the merge, at 1440 and
# 800. Roles take `ade` commands only with control, and control needs a delegated cgroup
# (control.md 3.3), which the first core never has. So this run has its own core in a systemd user
# scope with Delegate=yes; the core confirms the delegation over the runner's user bus, which the
# job's user-bus setup provides, and keeps the scratch runtime folder. Its alpha is a fresh
# repository in its own projects folder. The driver below starts the PM and the lead, then types
# each step's `ade` commands into the roles' tabs when the window asks (fake-claude.mjs runs them).
tasks_root="$work/tasks-root"
tasks_projects="$work/tasks-projects"
tasks_state="$work/tasks-state.json"
tasks_driver="$work/tasks-driver.mjs"
tasks_instance="${suffix}t"
tasks_scope="ade-e2e-tasks-$$"
mkdir -p "$out/tasks" "$out/lan" "$tasks_projects"
install -d -m 0700 "$tasks_root" "$tasks_root/config"
git init -q -b main "$tasks_projects/alpha"
git -C "$tasks_projects/alpha" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
  commit -q --allow-empty -m 'Start alpha'
git init -q -b main "$tasks_projects/overview-team"
git -C "$tasks_projects/overview-team" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
  commit -q --allow-empty -m 'Start Overview team'
# ADE-182: a registered project without roles, for the global «Агенты».
git init -q -b main "$tasks_projects/quiet"
git -C "$tasks_projects/quiet" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
  commit -q --allow-empty -m 'Start quiet'
printf 'config_version = 1\nprojects_root = "%s"\nrelay_url = "%s"\napp_url = "%s"\n' \
  "$tasks_projects" "http://127.0.0.1:47399" "http://127.0.0.1:47398" >"$tasks_root/config/config.toml"
cat >"$tasks_driver" <<'DRIVER'
// ADE-171: the harness's half of the task path run (real-core.js, ADE_E2E_TASKS).
// `setup` registers alpha on the task core in team mode with one Claude Code
// account and starts its PM and lead with control; `run <width>` answers the
// window's step notes by typing each step's `ade` commands into the roles'
// tabs (ui/e2e-phone/fake-claude.mjs runs them) and Git where an agent would.
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";

const [action, portFile, answers, notes, state, ...rest] = process.argv.slice(2);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const label = "Claude e2e";

function uuidv7() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let now = Date.now();
  for (let index = 5; index >= 0; index--) {
    bytes[index] = now % 256;
    now = Math.floor(now / 256);
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x70;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, "0"));
  return [
    hex.slice(0, 4),
    hex.slice(4, 6),
    hex.slice(6, 8),
    hex.slice(8, 10),
    hex.slice(10),
  ]
    .map((part) => part.join(""))
    .join("-");
}

async function until(what, probe, timeout = 60_000) {
  const end = Date.now() + timeout;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(200);
  }
}

/** One owner connection; replies are matched by id, other frames ignored. */
async function connect() {
  // The listener creates the file before it writes its JSON line.
  const owner = await until("the task core's port file", async () => {
    const port = await readFile(portFile, "utf8").catch(() => "");
    return port.endsWith("\n") ? JSON.parse(port) : null;
  });
  const socket = new WebSocket(`ws://127.0.0.1:${owner.port}/core`, {
    protocols: ["ade-core.1"],
    headers: { Origin: "http://127.0.0.1" },
  });
  socket.binaryType = "arraybuffer";
  const waiting = new Map();
  let first;
  const greeted = new Promise((resolve) => (first = resolve));
  socket.addEventListener("message", (event) => {
    if (typeof event.data !== "string") return;
    const frame = JSON.parse(event.data);
    if (frame.t === "res") waiting.get(frame.id)?.(frame);
    else first(frame);
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener(
      "error",
      () => reject(new Error("no connection to the task core")),
      { once: true },
    );
  });
  socket.send(
    JSON.stringify({
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-tasks-e2e", version: "0.1.0" },
      features: ["agents", "accounts", "usage", "control", "tasks", "create_project"],
      auth: { scheme: "loopback-token", proof: owner.token },
    }),
  );
  const welcome = await Promise.race([greeted, sleep(15_000)]);
  if (welcome?.t !== "welcome")
    throw new Error(`the task core did not welcome: ${welcome?.t}`);
  let next = 1;
  const once = (op, args, write) =>
    new Promise((resolve, reject) => {
      const id = next++;
      const timer = setTimeout(() => {
        waiting.delete(id);
        reject(new Error(`${op}: no reply within 30 s`));
      }, 30_000);
      waiting.set(id, (reply) => {
        waiting.delete(id);
        clearTimeout(timer);
        if (reply.ok) resolve(reply.result);
        else
          reject(
            Object.assign(
              new Error(`${op}: ${reply.error?.code} ${reply.error?.message}`),
              { code: reply.error?.code },
            ),
          );
      });
      socket.send(
        JSON.stringify({
          t: "req",
          id,
          op,
          args,
          ...(write ? { op_id: uuidv7() } : {}),
        }),
      );
    });
  // A core that has just served its port may still be starting (not_ready).
  const request = async (op, args, write = false) => {
    const end = Date.now() + 60_000;
    for (;;) {
      try {
        return await once(op, args, write);
      } catch (error) {
        if (error.code !== "not_ready" || Date.now() > end) throw error;
        await sleep(500);
      }
    }
  };
  return { request, close: () => socket.close() };
}

const roleOf = async (client, project, id) =>
  (await client.request("role.list", { project_id: project })).roles.find(
    (role) => role.id === id,
  );

/** Waits until the role's agent took its tab: the stand-in reads lines then. */
async function ready(client, project, id) {
  return until(`role ${id} running`, async () => {
    const role = await roleOf(client, project, id);
    return role?.terminal_id &&
      !["never_started", "starting", "ended"].includes(role.state)
      ? role
      : null;
  });
}

/** Types `ade <words> --json` into the role's tab; its JSON answer. */
async function ade(client, project, id, words) {
  const role = await ready(client, project, id);
  const answer = join(answers, `${id}.answer`);
  await rm(answer, { force: true });
  const tab = await client.request("terminal.attach", {
    terminal_id: role.terminal_id,
    mode: "control",
    window_bytes: 65_536,
  });
  const line = `ade ${JSON.stringify([...words, "--json"])}\r`;
  try {
    await client.request("terminal.input", {
      stream: tab.stream,
      expect_generation: tab.generation,
      data: Buffer.from(line).toString("base64"),
    });
  } finally {
    await client.request("terminal.detach", { stream: tab.stream });
  }
  await until(`the answer to ade ${words.slice(0, 2).join(" ")}`, () =>
    existsSync(answer),
  );
  const reply = JSON.parse(await readFile(answer, "utf8"));
  const out = reply.status === 0 ? reply.stdout : reply.stderr;
  if (reply.status !== 0)
    throw new Error(
      `ade ${words.slice(0, 2).join(" ")} exited ${reply.status}: ${out.trim().slice(-300)}`,
    );
  return JSON.parse(out.trim().split("\n").at(-1));
}

const git = (cwd, ...args) =>
  execFileSync(
    "git",
    ["-C", cwd, "-c", "user.name=ADE e2e", "-c", "user.email=e2e@example.invalid", ...args],
    { encoding: "utf8" },
  ).trim();

async function file(name, text) {
  const path = join(answers, name);
  await writeFile(path, text);
  return path;
}

async function setup() {
  const [repo] = rest;
  const client = await connect();
  try {
    const { project } = await client.request(
      "project.register",
      { path: repo, key: "alpha" },
      true,
    );
    await client.request("project.set_agent_mode", {
      project_id: project.id,
      mode: "team",
    });
    const { account } = await client.request(
      "account.create",
      { client: "claude_code", label, kind: "subscription", make_default: true },
      true,
    );
    // The lead starts agents below, and each such start asks the client who pays. In a folder with
    // this file the stand-in names the plan and has room, as for the accounts of the display pass.
    await writeFile(join(account.home.canonical_path, ".ade-display-pass-account"), "");
    await client.request("control.overage.set", {
      project_id: project.id,
      account_id: account.id,
      allowed: true,
    });
    const roles = {};
    for (const [key, title] of [
      ["pm", "ПМ"],
      ["lead", "Лид"],
    ]) {
      const started = await client.request(
        "agent.start",
        {
          project_id: project.id,
          role: { key, title },
          client: "claude_code",
          account_id: account.id,
          cwd: { kind: "project" },
          control: { set: key },
        },
        true,
      );
      roles[key] = started.role.id;
    }
    for (const id of Object.values(roles)) await ready(client, project.id, id);
    const overview = {
      name: "Overview team",
      key: "overview-team",
      code: { kind: "folder", path: join(dirname(repo), "overview-team") },
      agent_mode: "team",
      roles: [
        { key: "pm", title: "ПМ", client: "claude_code", model: "claude-opus-4-8" },
        { key: "lead", title: "Разработка", client: "codex", model: "gpt-6.2-sol" },
        { key: "design", title: "Дизайн", client: "qwen_code", model: "qwen3-coder-plus" },
      ].map((role) => ({ ...role, start: "later" })),
    };
    const { plan_hash } = await client.request("project.plan", { args: overview });
    const created = await client.request("project.create", { args: overview, plan_hash }, true);
    await client.request("control.overage.set", {
      project_id: created.project.id,
      account_id: account.id,
      allowed: true,
    });
    await client.request("agent.start", {
      project_id: created.project.id,
      role: { key: "pm", title: "ПМ" },
      client: "claude_code",
      model: "claude-opus-4-8",
      account_id: account.id,
      cwd: { kind: "project" },
      control: { set: "pm" },
    }, true);
    // ADE-182: a project with no roles at all beside the two teams.
    await client.request(
      "project.register",
      { path: join(dirname(repo), "quiet"), key: "quiet" },
      true,
    );
    await writeFile(state, JSON.stringify({ project: project.id, repo, roles }));
  } finally {
    client.close();
  }
}

/** The window's request for a step; its data. */
async function asked(name) {
  const path = join(notes, name);
  await until(`the window's ${name}`, () => existsSync(path), 240_000);
  return JSON.parse((await readFile(path, "utf8")) || "{}");
}

async function done(name, text) {
  const path = join(notes, name);
  await writeFile(`${path}.tmp`, text);
  await rename(`${path}.tmp`, path);
}

async function run() {
  const [width] = rest;
  const { project, repo, roles } = JSON.parse(await readFile(state, "utf8"));
  const n = width === "1440" ? 1 : 2;
  const key = `ALPHA-${n}`;
  const tree = `alpha-${n}`;
  const pm = (words) => ade(client, project, roles.pm, words);
  const lead = (words) => ade(client, project, roles.lead, words);
  let worker, reviewer, path, head;
  const steps = {
    async 1({ title }) {
      const body = await file(
        `${key}-body.md`,
        "Кнопка «Сбросить» возвращает счётчик к нулю.\n",
      );
      await pm([
        "task", "create", "--key", key, "--title", title,
        "--kind", "implementation", "--body", body,
        "--words", "Нужна кнопка, которая сбрасывает счётчик",
        "--said-at", new Date().toISOString(), "--source", "Чат с владельцем",
      ]);
    },
    async 2() {
      await pm(["task", "dispatch", key, "--to", "lead", "--for", "lead"]);
    },
    async 3() {
      const made = await lead(["worktree", "create", tree, "--branch", tree]);
      path = made.worktree.path;
      await lead(["task", "update", key, "--worktree", tree]);
      const started = await lead([
        "role", "start", `worker-${n}`, "--title", "Разработчик",
        "--worktree", tree, "--client", "claude_code", "--account", label,
        "--task", key, "--for", "work",
      ]);
      worker = started.role.id;
      await ready(client, project, worker);
    },
    async 4({ text }) {
      const question = await file(`${key}-question.md`, `${text}\n`);
      await pm([
        "mail", "send", "--to", "owner", "--task", key, "--question",
        "--text-file", question,
      ]);
    },
    async 5() {
      await writeFile(join(path, "reset.txt"), `${key}\n`);
      git(path, "add", "reset.txt");
      git(path, "commit", "-q", "-m", "Add the reset button");
      head = git(path, "rev-parse", "HEAD");
      await ade(client, project, worker, [
        "task", "return", key, "--ready", "--summary", "Кнопка готова",
        "--head", head, "--all-done",
      ]);
    },
    async 6() {
      const started = await lead([
        "role", "start", `reviewer-${n}`, "--title", "Ревьюер",
        "--worktree", tree, "--client", "claude_code", "--account", label,
        "--task", key, "--for", "review",
      ]);
      reviewer = started.role.id;
      await ready(client, project, reviewer);
    },
    async 7() {
      const findings = await file(`${key}-findings.json`, "[]");
      const report = await file(`${key}-review.md`, "Кнопка сбрасывает счётчик.\n");
      await ade(client, project, reviewer, [
        "review", "submit", key, "--approve", "--head", head,
        "--findings", findings, "--report", report,
      ]);
    },
    // The approval is a step of its own: the window sees it before the merge.
    async 8() {
      await lead(["merge", "approve", key, "--head", head]);
    },
    async 9() {
      git(repo, "merge", "-q", "--ff-only", head);
      await lead(["merge", "record", key, "--commit", head]);
    },
  };
  const client = await connect();
  try {
    for (let step = 1; step <= 9; step++) {
      const data = await asked(`tasks-${width}-step-${step}`);
      try {
        await steps[step](data);
        console.log(`step ${step} done`);
        await done(`tasks-${width}-done-${step}`, `ok ${head ?? ""}`.trim());
      } catch (error) {
        await done(`tasks-${width}-done-${step}`, `fail ${error.message}`);
        throw error;
      }
    }
  } finally {
    client.close();
  }
}

// ADE-452: two questions to the owner once the window shows the notices. The second waits for
// the first one's notice, so the notices come in the order of the questions.
async function notices() {
  const { project, roles } = JSON.parse(await readFile(state, "utf8"));
  const client = await connect();
  try {
    await asked("notices-service");
    await client.request("notifications.configure", { desktop: true, telegram: false });
    const rows = [];
    for (const text of ["Какой срок возврата указать?", "Нужна ли печать накладных?"]) {
      if (rows.length > 0) await asked("notices-first");
      const question = await file("notice-question.md", `${text}\n`);
      const { message } = await ade(client, project, roles.pm, [
        "mail", "send", "--to", "owner", "--question", "--text-file", question,
      ]);
      rows.push(message.id);
    }
    await done("notices-rows", JSON.stringify(rows));
  } finally {
    client.close();
  }
}

try {
  if (action === "setup") await setup();
  else if (action === "run") await run();
  else if (action === "notices") await notices();
  else throw new Error(`unknown action ${action}`);
} catch (error) {
  console.error(`task path driver: ${error?.message ?? error}`);
  process.exit(1);
}
DRIVER

# One window of the task path at `$1` x `$2`. The steps start roles and wait for them, so its
# limit is longer than window()'s; the checks are the same.
tasks_window() {
  local width=$1 height=$2 log="$out/tasks-$1.log" run=0 started=$SECONDS
  local display=(xvfb-run --auto-servernum --server-args="-screen 0 ${width}x${height}x24"
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11)
  if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
    start_weston "$width" "$height" "ade-e2e-tasks-$width" || {
      echo "Weston did not start for the task path at ${width}px" >&2
      status=1
      tasks_failed=1
      return
    }
    display=(env -u DISPLAY "${russian[@]}" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh"
      WAYLAND_DISPLAY="ade-e2e-tasks-$width" GDK_BACKEND=wayland)
  fi
  node "$tasks_driver" run "$tasks_root/port.json" "$out/tasks" "$out/lan" "$tasks_state" \
    "$width" >"$out/tasks-driver-$width.log" 2>&1 &
  tasks_driver_pid=$!
  timeout --kill-after=5s 300s "${display[@]}" ADE_E2E_SCRIPT="$tasks_script" \
    ADE_E2E_ROOT="$tasks_root" ADE_E2E_INSTANCE="$tasks_instance" "$desktop" >"$log" 2>&1 || run=$?
  stop_weston
  grep '^ADE_E2E ' "$log" || true
  echo "Task path window at ${width}px took $((SECONDS - started)) s"
  if ! grep -q '^ADE_E2E finished failures=0$' "$log" || ((run != 0)); then
    echo "Task path run at ${width}px failed (exit $run); see $log" >&2
    tail -n 40 "$log" >&2
    status=1
    tasks_failed=1
    kill "$tasks_driver_pid" 2>/dev/null || true
  fi
  if ! wait "$tasks_driver_pid" && ((tasks_failed == 0)); then
    echo "The task path driver at ${width}px failed" >&2
    status=1
    tasks_failed=1
  fi
  tail -n 20 "$out/tasks-driver-$width.log"
  tasks_driver_pid=
}

# The same core-backed project at the wide width from the bug report.
overview_window() {
  local script="$work/overview.js" width=2300 height=900
  {
    printf '%s\n' 'globalThis.ADE_E2E_OVERVIEW = true;'
    cat "$ADE_E2E_SCRIPT"
  } >"$script"
  local display=(xvfb-run --auto-servernum --server-args="-screen 0 ${width}x${height}x24"
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11)
  if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
    start_weston "$width" "$height" ade-e2e-overview || {
      echo "Weston did not start for Overview at ${width}px" >&2
      status=1
      return
    }
    display=(env -u DISPLAY "${russian[@]}" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh"
      WAYLAND_DISPLAY=ade-e2e-overview GDK_BACKEND=wayland)
  fi
  window "$out/overview-$width.log" "${display[@]}" ADE_E2E_SCRIPT="$script" \
    ADE_E2E_ROOT="$tasks_root" ADE_E2E_INSTANCE="$tasks_instance" "$desktop"
  stop_weston
}

# ADE-452: a window on the runner's user bus, where it stands in for the desktop's notification
# service too. The task core sends its notices there and hands the presses back. The first run is
# open when a notice is pressed; the second is started on a row, as the core starts ADE.
notices_window() {
  local mode=$1 script="$work/notices.js" socket="ade-e2e-notices-$1"
  shift
  {
    printf 'globalThis.ADE_E2E_NOTICES = "%s";\n' "$mode"
    cat "$ADE_E2E_SCRIPT"
  } >"$script"
  local display=(xvfb-run --auto-servernum --server-args="-screen 0 1440x900x24"
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11)
  if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
    start_weston 1440 900 "$socket" || {
      echo "Weston did not start for the notices" >&2
      status=1
      return
    }
    display=(env -u DISPLAY "${russian[@]}" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh"
      WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland)
  fi
  window "$out/notices-$mode.log" "${display[@]}" ADE_E2E_SCRIPT="$script" \
    ADE_E2E_ROOT="$tasks_root" ADE_E2E_INSTANCE="$tasks_instance" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" "$desktop" "$@"
  stop_weston
}

notice_presses() {
  local row
  node "$tasks_driver" notices "$tasks_root/port.json" "$out/tasks" "$out/lan" "$tasks_state" \
    >"$out/tasks-driver-notices.log" 2>&1 &
  tasks_driver_pid=$!
  notices_window press
  ((status == 0)) || kill "$tasks_driver_pid" 2>/dev/null || true
  if ! wait "$tasks_driver_pid"; then
    echo "The notices driver failed" >&2
    tail -n 20 "$out/tasks-driver-notices.log" >&2
    status=1
  fi
  tasks_driver_pid=
  ((status == 0)) || return 0
  row=$(node -p 'JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"))[0]' \
    "$out/lan/notices-rows")
  notices_window start --open "?section=overview&waiting=$row"
}

tasks_script="$work/tasks.js"
{
  printf '%s\n' 'globalThis.ADE_E2E_TASKS = true;'
  cat "$ADE_E2E_SCRIPT"
} >"$tasks_script"
if ! command -v systemd-run >/dev/null || [[ ! -S $user_runtime/bus ]]; then
  echo "FAIL: the task path run needs a systemd user manager and its bus at $user_runtime/bus" >&2
  status=1
else
  XDG_RUNTIME_DIR="$user_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" \
    systemd-run --user --scope --quiet --collect --unit="$tasks_scope" -p Delegate=yes -- \
    env XDG_RUNTIME_DIR="$scratch_runtime" ADE_E2E_TASKS="$out/tasks" \
    "$core" --service --test-loopback "$tasks_root/port.json" --test-origin http://127.0.0.1 \
    --test-root "$tasks_root" --test-instance "$tasks_instance" >"$out/tasks-core.log" 2>&1 &
  tasks_core_pid=$!
  for ((i = 0; i < 300; i++)); do
    [[ ! -s $tasks_root/port.json ]] || break
    kill -0 "$tasks_core_pid" 2>/dev/null || break
    sleep 0.1
  done
  if [[ ! -s $tasks_root/port.json ]]; then
    echo "FAIL: the task core did not serve within 30 s" >&2
    tail -n 40 "$out/tasks-core.log" >&2
    status=1
  elif ! node "$tasks_driver" setup "$tasks_root/port.json" "$out/tasks" "$out/lan" \
    "$tasks_state" "$tasks_projects/alpha" >"$out/tasks-setup.log" 2>&1; then
    echo "FAIL: the task path setup failed" >&2
    cat "$out/tasks-setup.log" >&2
    status=1
  else
    echo "Task path at 1440x900, then 800x600"
    tasks_failed=0
    tasks_window 1440 900
    if ((tasks_failed)); then
      echo "Skipping the task path at 800x600 after the 1440x900 failure"
    else
      tasks_window 800 600
    fi
    if ((tasks_failed == 0)); then overview_window; fi
    if ((status == 0)); then notice_presses; fi
  fi
fi
# ADE-205 uses its own runtime-only user unit. The windows enable once,
# capture the enabled state at desktop widths, then disable after a restart.
autostart_systemctl() {
  XDG_RUNTIME_DIR="$user_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" \
    systemctl --user --no-ask-password --no-pager "$@"
}

autostart_window() {
  local mode=$1 width=$2 height=$3 script="$work/start-at-login.js"
  local socket="ade-e2e-autostart-$width"
  {
    printf 'globalThis.ADE_E2E_AUTOSTART = "%s";\n' "$mode"
    cat "$ADE_E2E_SCRIPT"
  } >"$script"
  local display=(xvfb-run --auto-servernum --server-args="-screen 0 ${width}x${height}x24"
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11)
  if command -v weston >/dev/null && command -v weston-screenshooter >/dev/null; then
    start_weston "$width" "$height" "$socket" || return 1
    display=(env -u DISPLAY "${russian[@]}" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh"
      WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland)
  fi
  window "$out/start-at-login-$width.log" "${display[@]}" ADE_E2E_SCRIPT="$script" \
    ADE_E2E_ROOT="$autostart_root" ADE_E2E_INSTANCE="$autostart_instance" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" "$desktop"
  stop_weston
  ((status == 0))
}

check_autostart() {
  local expected_enabled=$1 expected_active=$2 enabled active
  enabled=$(autostart_systemctl is-enabled "$autostart_unit") || true
  active=$(autostart_systemctl is-active "$autostart_unit") || true
  printf 'Start at login fixture: %s, %s\n' "$enabled" "$active"
  [[ $enabled == "$expected_enabled" && $active == "$expected_active" ]]
}

start_at_login() {
  autostart_instance="${suffix}login"
  autostart_root="$work/login"
  autostart_unit="ade-core-test-$autostart_instance.service"
  install -d -m 0700 "$autostart_root" "$autostart_root/config" || return 1
  mkdir -p "$user_runtime/systemd/user" || return 1
  cp "$root/config/config.toml" "$autostart_root/config/config.toml" || return 1
  autostart_unit_path="$user_runtime/systemd/user/$autostart_unit"
  cat >"$autostart_unit_path" <<EOF
[Service]
Type=notify
TimeoutStartSec=30
TimeoutStopSec=45
Environment="HOME=$home"
Environment="XDG_RUNTIME_DIR=$user_runtime"
Environment="DBUS_SESSION_BUS_ADDRESS=unix:path=$user_runtime/bus"
ExecStart="$core" --service --test-loopback "$autostart_root/port.json" --test-origin http://127.0.0.1 --test-root "$autostart_root" --test-instance "$autostart_instance"
[Install]
WantedBy=default.target
EOF
  autostart_systemctl daemon-reload &&
    autostart_systemctl start "$autostart_unit" &&
    check_autostart disabled active &&
    autostart_window enable 1440 900 &&
    check_autostart enabled-runtime active &&
    autostart_window capture 1024 768 &&
    autostart_window capture 1200 800 &&
    # The e2e window omits the native close command. Use the same systemd
    # stop operation as the Linux close path, and wait for it here.
    autostart_systemctl stop "$autostart_unit" &&
    check_autostart enabled-runtime inactive &&
    rm -f -- "$autostart_root/port.json" &&
    autostart_systemctl start "$autostart_unit" &&
    autostart_window disable 800 600 &&
    check_autostart disabled active
}

if ((status == 0)) && ! start_at_login; then
  echo "FAIL: start at login fixture did not complete" >&2
  status=1
fi
if [[ $suite == all && ${GITHUB_ACTIONS:-} == true ]] && ((status == 0)); then
  display_pass || status=1
fi
exit "$status"
