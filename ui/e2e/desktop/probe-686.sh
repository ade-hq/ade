# shellcheck shell=bash
# Probe only, never merged (ADE-686): the terminal in the real window without WebGL, under Weston.
probe_686() {
  mkdir -p "$out/lan"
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
  ' "$repo/ui/e2e-phone/core.mjs" "$root/port.json" "$projects/alpha"
  {
    printf 'globalThis.ADE_E2E_PROBE686 = { sample: "%s" };\n' \
      "$repo/ui/e2e/desktop/probe-686-sample.sh"
    cat "$ADE_E2E_SCRIPT"
  } >"$work/probe-686.js"
  if start_weston 1440 900 ade-e2e-probe; then
    ADE_E2E_SCRIPT="$work/probe-686.js" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      window "$out/probe-686.log" env -u DISPLAY "${russian[@]}" \
      WAYLAND_DISPLAY=ade-e2e-probe GDK_BACKEND=wayland "$desktop"
    stop_weston
  else
    echo "Weston did not start for the probe" >&2
    status=1
  fi
}
