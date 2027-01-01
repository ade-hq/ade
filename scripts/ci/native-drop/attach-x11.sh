#!/usr/bin/env bash
# ADE-1206 proof, branch real/ade-1206-window-drop-x11 only. Hosted runners only: it refuses
# without CI.
#
#   attach-x11.sh <ade-desktop with the e2e feature> <ade-core with the test loopback>
#
# Drags a real file under Xvfb from a GTK drag source (drag-source.py) with the pointer moved by
# xdotool, first onto the control's own GTK drop target (arm A: this runner carries a real X11
# drop), then onto the terminal of a running agent in the adehq window (arm P). The window is the
# product's shell and page on a real test core; the agent is the stand-in Claude Code of
# ui/e2e-phone/fake-claude.mjs, started with the button on the overview by attach.js.
# Arm P passes when the frame with its words showed while the file was held, the file stands in
# the agent's attachment folder with the fixture's hash, and the page says it is in the input
# line. The log names the fixture by file name, size and hash only.
set -euo pipefail

if [[ -z ${CI:-} ]]; then
  echo "This probe runs on hosted runners only" >&2
  exit 2
fi
if (($# != 2)); then
  echo "Usage: $0 <ade-desktop> <ade-core>" >&2
  exit 2
fi
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if [[ -z ${ADE_DROP_INSIDE:-} ]]; then
  exec env ADE_DROP_INSIDE=1 xvfb-run --auto-servernum \
    --server-args='-screen 0 1600x900x24 -noreset' bash "${BASH_SOURCE[0]}" "$@"
fi

desktop=$(realpath "$1")
core=$(realpath "$2")
repo=$PWD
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

# A test core of its own, as scripts/desktop-e2e.sh starts one, with one repository.
root="$work/root"
home="$work/home"
project="$home/project/drop-fixture"
install -d -m 0700 "$root" "$root/config" "$work/runtime"
mkdir -p "$project" "$home/.config" "$home/bin"
git init -q -b main "$project"
git -C "$project" -c user.name='ADE e2e' -c user.email=e2e@example.invalid \
  commit -q --allow-empty -m 'Drop fixture'
printf 'config_version = 1\nprojects_root = "%s"\nrelay_url = "%s"\napp_url = "%s"\n' \
  "$home/project" "http://127.0.0.1:47399" "http://127.0.0.1:47398" >"$root/config/config.toml"
# The stand-in Claude Code of scripts/desktop-e2e.sh: it answers the version, says nothing about
# the sign-in, and a role launch hands over to the client that reports through ADE's hooks.
cat >"$home/bin/claude" <<SH
#!/bin/sh
[ "\$1" = --version ] && { echo '2.1.340 (Claude Code)'; exit 0; }
[ "\$1" = --safe-mode ] && exec "$(command -v node)" "$repo/ui/e2e-phone/claude-question.mjs" nobody
[ "\$1 \$2" = "auth status" ] && exit 0
for arg do case "\$arg" in --session-id|--resume)
  exec "$(command -v node)" "$repo/ui/e2e-phone/fake-claude.mjs" "\$@" ;;
esac; done
exit 0
SH
chmod +x "$home/bin/claude"
# The core probes a login shell, which can reset the inherited PATH.
printf '%s\n' 'export PATH="$HOME/bin:$PATH"' >"$home/.bash_profile"
unset DBUS_SESSION_BUS_ADDRESS GH_CONFIG_DIR GH_TOKEN GITHUB_TOKEN
export PATH="$home/bin:$PATH"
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
  echo "ARM linux-x11 P adehq=not-started reason=no-test-core"
  exit 1
fi
# The project, which has one agent until someone asks for a team, and the account its start needs
# (adapters.md 8).
if ! node --input-type=module -e '
  const { ownerRequest } = await import(process.argv[1]);
  const [port, path] = process.argv.slice(2);
  const ask = (op, args, features) => ownerRequest(port, "http://127.0.0.1", op, args, features);
  // The owner endpoint answers while the store and Git are still starting.
  let project;
  for (let i = 0; !project; i++) {
    try {
      ({ project } = await ask("project.register", { path, name: "drop-fixture" }));
    } catch (error) {
      if (i >= 120) throw error;
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
  await ask(
    "account.create",
    { client: "claude_code", label: "Claude drop", kind: "subscription", make_default: true },
    ["accounts"],
  );
  console.log("fixture ready");
' "$repo/ui/e2e-phone/core.mjs" "$root/port.json" "$project" >"$out/fixture.log" 2>&1; then
  cat "$out/fixture.log"
  echo "ARM linux-x11 P adehq=not-started reason=no-fixture"
  exit 1
fi
cat "$out/fixture.log"

echo "--- arm P: the agent's terminal in the adehq window"
log="$out/adehq-P.log"
notes="$out/notes-P"
mkdir -p "$notes/lan"
env -u WAYLAND_DISPLAY -u LANGUAGE -u LC_ALL -u LC_MESSAGES -u LC_CTYPE LANG=ru_RU.UTF-8 \
  GDK_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 \
  ADE_E2E_ROOT="$root" ADE_E2E_INSTANCE="$suffix" ADE_E2E_OUT="$notes" \
  ADE_E2E_SCRIPT="$here/attach.js" "$desktop" >"$log" 2>&1 &
pid=$!
pids+=("$pid")
for ((i = 0; i < 1800; i++)); do
  ! grep -Eq 'drop-attach (ready|failed)' "$log" || break
  kill -0 "$pid" 2>/dev/null || break
  sleep 0.1
done
if ! grep -Fq 'drop-attach ready' "$log"; then
  shot adehq-P-not-ready
  grep -E '^ADE_E2E ' "$log" || tail -n 40 "$log"
  echo "ARM linux-x11 P adehq=not-started reason=terminal-not-ready"
  exit 1
fi
ready=$(grep -m1 -F 'drop-attach ready' "$log")
to_x=$(sed -n 's/.* x=\([0-9]*\) .*/\1/p' <<<"$ready")
to_y=$(sed -n 's/.* y=\([0-9]*\) .*/\1/p' <<<"$ready")
window=$(xdotool search --onlyvisible --name '^adehq$' | tail -n 1)
xdotool getwindowgeometry "$window" | sed 's/^/adehq window: /'
eval "$(xdotool getwindowgeometry --shell "$window")"
sleep 1
# The display has one device pixel to the page's pixel, so the page's point is the screen's.
drag $((source_x + 90)) $((source_y + 90)) $((X + to_x)) $((Y + to_y)) adehq-P
sleep 2
printf 'driver\n' >"$notes/lan/drop-done.tmp"
mv "$notes/lan/drop-done.tmp" "$notes/lan/drop-done"
for ((i = 0; i < 900; i++)); do
  kill -0 "$pid" 2>/dev/null || break
  sleep 0.1
done
shot adehq-P-end
kill "$pid" 2>/dev/null || true
grep -E '^ADE_E2E ' "$log" || true
cat "$out/source.log"

prompt=never inserted=no published=none state=unread
! grep -q -F 'drop-attach prompt text=' "$log" || prompt=shown
! grep -q -F 'drop-attach verdict' "$log" ||
  inserted=$(sed -n 's/.*drop-attach verdict .* inserted=\([a-z]*\).*/\1/p' "$log" | head -n 1)
! grep -q -F 'drop-attach verdict' "$log" ||
  state=$(sed -n 's/.*drop-attach verdict .* state=\([a-z_]*\) .*/\1/p' "$log" | head -n 1)
folder="$project/.adehq/attachments"
if [[ -d $folder ]]; then
  while IFS= read -r -d '' file; do
    published=differs
    if [[ $(sha256sum "$file" | cut -d' ' -f1) == "$hash" ]]; then
      published=match
      break
    fi
  done < <(find "$folder" -type f -print0)
fi
echo "ARM linux-x11 P prompt=$prompt published=$published inserted=$inserted agent=$state"
[[ $prompt == shown && $published == match && $inserted == yes ]] &&
  grep -Fq 'ADE_E2E finished failures=0' "$log"
