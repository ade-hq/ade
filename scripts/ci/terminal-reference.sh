#!/usr/bin/env bash
# ADE-280, round 1 only (removed with its call in scripts/desktop-smoke.sh and the foot packages in
# scripts/ci/hosted-setup.sh before the final head): the native-terminal reference for
# ui/e2e/research-terminal-render.spec.ts. foot draws the same sample under headless Weston at the
# font size ADE used before (13px) and the one it moves to (13.34px), at device pixel ratios 1,
# 1.25 and 1.5. A ratio is the font, padding and output size multiplied by it, which is what a
# terminal that supports fractional scaling draws. foot needs a wl_seat, which Weston's headless
# backend does not offer, so Weston runs its X11 backend on one Xvfb, whose core keyboard and
# pointer make the seat. Shots go to artifacts/desktop/terminal-reference/; anything missing is
# reported, never fatal.
set -uo pipefail
repo=$PWD
out=$repo/artifacts/desktop/terminal-reference
mkdir -p "$out" "$repo/.tmp"
for tool in foot weston weston-screenshooter Xvfb bun; do
  if ! command -v "$tool" >/dev/null; then
    echo "terminal reference: $tool is missing, no shots" >&2
    exit 0
  fi
done
export LC_ALL=C.UTF-8
sample=$(mktemp "$repo/.tmp/terminal-sample.XXXXXX")
runtime=$(mktemp -d "$repo/.tmp/terminal-reference.XXXXXX")
weston_pid='' foot_pid='' xvfb_pid=''
stop() {
  local pid
  for pid in $foot_pid $weston_pid; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  foot_pid='' weston_pid=''
}
finish() {
  stop
  if [[ -n $xvfb_pid ]]; then
    kill "$xvfb_pid" 2>/dev/null || true
    wait "$xvfb_pid" 2>/dev/null || true
  fi
  rm -rf -- "$runtime" "$sample"
}
trap finish EXIT
if ! bun -e 'import { renderSample } from "./ui/e2e/research-terminal-render.sample.ts";
process.stdout.write(renderSample);' >"$sample"; then
  echo "terminal reference: could not print the sample" >&2
  exit 0
fi
{
  foot --version
  weston --version
  echo "fc-match: $(fc-match 'JetBrains Mono')"
  fc-list 'JetBrains Mono' file
} >"$out/versions.txt" 2>&1
export XDG_RUNTIME_DIR=$runtime XDG_CONFIG_HOME=$runtime/config

# One X server for every shot, large enough for the 1.5 ratio; -displayfd picks a free display.
Xvfb -displayfd 9 -screen 0 1600x1100x24 -nolisten tcp 9>"$runtime/display" \
  >"$out/xvfb.log" 2>&1 &
xvfb_pid=$!
for ((attempt = 0; attempt < 50; attempt++)); do
  [[ ! -s $runtime/display ]] || break
  kill -0 "$xvfb_pid" 2>/dev/null || break
  sleep 0.1
done
if [[ ! -s $runtime/display ]]; then
  echo "terminal reference: Xvfb did not start, no shots" >&2
  exit 0
fi
DISPLAY=":$(head -n 1 "$runtime/display")"
export DISPLAY

scaled() { awk -v value="$1" -v ratio="$2" 'BEGIN { printf "%.0f", value * ratio }'; }

for size in 13 13.34; do
  for ratio in 1 1.25 1.5; do
    name="foot-${size}px-dpr${ratio}"
    socket="ade-reference-${size/./-}-${ratio/./-}"
    ready="$runtime/$socket.ready"
    width=$(scaled 1000 "$ratio")
    height=$(scaled 660 "$ratio")
    pad=$(scaled 12 "$ratio")
    pixels=$(awk -v value="$size" -v ratio="$ratio" 'BEGIN { printf "%.3f", value * ratio }')
    for shell in kiosk kiosk-shell.so; do
      weston --backend=x11 --renderer=pixman --shell="$shell" --socket="$socket" \
        --width="$width" --height="$height" --output-count=1 --no-config --idle-time=0 --debug \
        >"$out/$name-weston.log" 2>&1 &
      weston_pid=$!
      for ((attempt = 0; attempt < 50; attempt++)); do
        [[ ! -S $runtime/$socket ]] || break
        kill -0 "$weston_pid" 2>/dev/null || break
        sleep 0.1
      done
      [[ -S $runtime/$socket ]] && break
      stop
    done
    if [[ ! -S $runtime/$socket ]]; then
      echo "terminal reference: Weston did not start for $name" >&2
      continue
    fi
    # shellcheck disable=SC2016 # the inner shell expands its own arguments
    WAYLAND_DISPLAY=$socket foot -o "font=JetBrains Mono:pixelsize=$pixels" \
      -o "pad=${pad}x${pad}" sh -c 'cat "$1"; : >"$2"; exec sleep 60' sh "$sample" "$ready" \
      >"$out/$name-foot.log" 2>&1 &
    foot_pid=$!
    for ((attempt = 0; attempt < 100; attempt++)); do
      [[ ! -e $ready ]] || break
      kill -0 "$foot_pid" 2>/dev/null || break
      sleep 0.1
    done
    if [[ -e $ready ]]; then
      # foot draws on the frame after the last byte; a short bounded wait for that frame.
      sleep 0.5
      if WAYLAND_DISPLAY=$socket bash scripts/desktop-shot.sh "$out/$name.png"; then
        echo "terminal reference: $name.png (${width}x${height}, font ${pixels}px, pad ${pad}px)"
      else
        echo "terminal reference: no shot for $name" >&2
      fi
    else
      echo "terminal reference: foot did not draw the sample for $name" >&2
    fi
    stop
  done
done
