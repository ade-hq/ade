# Sourced by the desktop real-core runner after its ordinary scenarios.
display_pass() {
  local capture="$repo/ui/e2e/desktop" display_root="$work/display-root"
  local display_projects="$work/display-projects" bin="$work/display-bin"
  local instance="${suffix}d" scope="ade-e2e-display-pass-$$"
  local shots="$out/display-pass" lang width height socket script display_pid
  if ! command -v weston >/dev/null || ! command -v weston-screenshooter >/dev/null; then
    echo "Display pass requires headless Weston's screenshot tool" >&2
    return 1
  fi
  mkdir -p "$bin" "$display_projects" "$shots/lan" || return 1
  install -d -m 0700 "$display_root" "$display_root/config" || return 1
  # A distinct executable directory lets the CI fixture wrap just this core's
  # replay sidecar. The ordinary desktop e2e core keeps its bundled executable.
  ln "$core" "$bin/ade-core" || return 1
  cat >"$bin/ade-replay" <<WRAPPER
#!/usr/bin/env bash
exec node "$capture/display-pass-replay.mjs" "$target/debug/ade-replay" "\$@"
WRAPPER
  chmod 700 "$bin/ade-replay" || return 1
  printf 'config_version = 1\nprojects_root = "%s"\n' "$display_projects" \
    >"$display_root/config/config.toml" || return 1
  XDG_RUNTIME_DIR="$user_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" \
    systemd-run --user --scope --quiet --collect --unit="$scope" -p Delegate=yes -- \
    env XDG_RUNTIME_DIR="$scratch_runtime" \
    "$bin/ade-core" --service --test-loopback "$display_root/port.json" \
    --test-origin http://127.0.0.1 --test-root "$display_root" --test-instance "$instance" \
    >"$shots/core.log" 2>&1 &
  display_pid=$!
  if ADE_E2E_OUT="$shots" node "$capture/display-pass-fixture.mjs" \
    "$display_root" "$instance" "$bin/ade-core" >"$shots/fixture.log" 2>&1; then
    local floating="$work/ade-768-floating.js" socket="ade-e2e-ade-768-floating"
    {
      cat <<'JS'
globalThis.ADE_E2E_DISPLAY_PASS = async ({ call, until }) => {
  const read = () => `${window.innerWidth}x${window.innerHeight}`;
  const before = read();
  await call("e2e_request_window_size", { width: 500, height: 400 });
  await until("the floating window to resize", () => read() !== before);
  await new Promise((done) => setTimeout(done, 500));
  await call("e2e_log", {
    line: `floating resize: ${before} -> ${read()}, asked for 500x400`,
  });
  await call("e2e_shot", { name: "ade-768-floating-minimum" });
};
JS
      cat "$ADE_E2E_SCRIPT"
    } >"$floating"
    if start_weston 1440 900 "$socket" desktop; then
      window "$shots/ade-768-floating.log" env -u DISPLAY "${russian[@]}" \
        ADE_E2E_OUT="$shots" ADE_E2E_ROOT="$display_root" ADE_E2E_INSTANCE="$instance" \
        ADE_E2E_SCRIPT="$floating" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
        WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland "$desktop"
      stop_weston
    else
      echo "Weston desktop shell did not start" >&2
      status=1
    fi
    local compact="$work/ade-768-compact.js"
    {
      printf '%s\n' 'globalThis.ADE_E2E_FRAME_SIZE = [800, 600];'
      cat "$capture/ade-768-frames.js" "$ADE_E2E_SCRIPT"
    } >"$compact"
    socket="ade-e2e-ade-768-compact"
    if start_weston 800 600 "$socket"; then
      window "$shots/ade-768-compact.log" env -u DISPLAY "${russian[@]}" \
        ADE_E2E_OUT="$shots" ADE_E2E_ROOT="$display_root" ADE_E2E_INSTANCE="$instance" \
        ADE_E2E_SCRIPT="$compact" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
        WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland "$desktop"
      stop_weston
    else
      status=1
    fi
    for lang in en ru; do
      script="$work/display-pass-$lang.js"
      {
        printf 'globalThis.ADE_E2E_LANGUAGE = "%s";\n' "$lang"
        cat "$capture/display-pass.js" "$ADE_E2E_SCRIPT"
      } >"$script"
      local -a locale=("${russian[@]}")
      [[ $lang != en ]] || locale=("${other[@]}")
      for width in 800 1024 1200 1440; do
        case "$width" in
          800) height=600 ;;
          1024) height=768 ;;
          1200) height=800 ;;
          1440) height=900 ;;
        esac
        socket="ade-e2e-display-$lang-$width"
        if ! start_weston "$width" "$height" "$socket"; then
          echo "Weston could not start for the $lang display pass at ${width}px" >&2
          status=1
          continue
        fi
        window "$shots/$lang-$width.log" env -u DISPLAY "${locale[@]}" \
          ADE_E2E_OUT="$shots" ADE_E2E_ROOT="$display_root" ADE_E2E_INSTANCE="$instance" \
          ADE_E2E_SCRIPT="$script" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
          WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland "$desktop"
        stop_weston
      done
    done
    if ((status == 0)); then
      ADE_E2E_OUT="$shots" node "$capture/display-pass-fixture.mjs" \
        "$display_root" "$instance" "$bin/ade-core" approve >>"$shots/fixture.log" 2>&1 || {
        tail -n 20 "$shots/fixture.log" >&2
        status=1
      }
    fi
  else
    tail -n 30 "$shots/fixture.log" >&2
    status=1
  fi
  XDG_RUNTIME_DIR="$user_runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$user_runtime/bus" \
    systemctl --user stop "$scope.scope" || status=1
  wait "$display_pid" 2>/dev/null || true
  return "$status"
}
