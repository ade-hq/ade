# shellcheck shell=bash
# Probe only, never merged (ADE-681): the terminal's scrollbar in the real window, once under Xvfb
# with a pointer and a wheel that X gives, once under Weston with events the page makes. The Xvfb
# frames are its framebuffer as it stands (an xwd file with the name of a picture).
probe_681() {
  mkdir -p "$out/lan" "$work/fb"
  node --input-type=module -e '
    const { ownerRequest } = await import(process.argv[1]);
    // The port is served before the core is ready, and it says so itself (not_ready).
    const start = Date.now();
    for (;;) {
      try {
        await ownerRequest(process.argv[2], "http://127.0.0.1", "project.register",
          { path: process.argv[3], key: "alpha" }, ["agents", "accounts"]);
        break;
      } catch (error) {
        if (!error.message.includes("(not_ready)") || Date.now() - start > 60_000) throw error;
        await new Promise((done) => setTimeout(done, 200));
      }
    }
    console.log(`The core took the project after ${Date.now() - start} ms`);
  ' "$repo/ui/e2e-phone/core.mjs" "$root/port.json" "$projects/alpha"
  cat >"$work/fb-shot.sh" <<SHOT
#!/usr/bin/env bash
exec gzip -1 -c "$work/fb/Xvfb_screen0" >"\$1.xwd.gz"
SHOT
  cat >"$work/pointer.sh" <<'POINTER'
#!/usr/bin/env bash
notes=$1
shift
"$@" &
app=$!
next=1
while kill -0 "$app" 2>/dev/null; do
  if [[ -f $notes/probe-$next ]]; then
    read -ra words <"$notes/probe-$next"
    xdotool "${words[@]}" && : >"$notes/probed-$next"
    next=$((next + 1))
  fi
  sleep 0.02
done
wait "$app"
POINTER
  chmod +x "$work/fb-shot.sh" "$work/pointer.sh"
  local name pointer
  for name in x11 wayland; do
    pointer=false
    [[ $name != x11 ]] || pointer=true
    {
      printf 'globalThis.ADE_E2E_PROBE681 = { pointer: %s, label: "%s" };\n' "$pointer" "$name"
      cat "$ADE_E2E_SCRIPT"
    } >"$work/probe-$name.js"
  done
  ADE_E2E_SCRIPT="$work/probe-x11.js" ADE_E2E_SHOT="$work/fb-shot.sh" window "$out/probe-x11.log" \
    xvfb-run --auto-servernum --server-args="-screen 0 1440x900x24 -noreset -fbdir $work/fb" \
    env -u WAYLAND_DISPLAY "${russian[@]}" GDK_BACKEND=x11 \
    bash "$work/pointer.sh" "$out/lan" "$desktop"
  if start_weston 1440 900 ade-e2e-probe; then
    ADE_E2E_SCRIPT="$work/probe-wayland.js" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/probe-wayland.log" env -u DISPLAY "${russian[@]}" \
      WAYLAND_DISPLAY=ade-e2e-probe GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for the probe" >&2
    status=1
  fi
}
