# ADE-641 probe, not for main. Sourced by the desktop real-core runner after the display pass:
# three windows on a core of their own, at 1440x900 under headless Weston, where the theme changes
# while the window is open (theme-probe.js).

# Sets GTK's theme when the window asks, live: GTK on Wayland follows GSettings, whose keyfile
# backend needs no session bus. WebKitGTK takes the page's colour scheme from that theme's name.
theme_probe_system() {
  local shots=$1 round i scheme
  for round in 1 2; do
    for ((i = 0; i < 1000; i++)); do
      [[ ! -e $shots/lan/theme-system-$round ]] || break
      sleep 0.1
    done
    scheme=$(<"$shots/lan/theme-system-$round") || return 1
    theme_probe_gtk "$scheme" || return 1
  done
}

theme_probe_gtk() {
  local name=Adwaita
  [[ $1 != dark ]] || name=Adwaita-dark
  GSETTINGS_BACKEND=keyfile gsettings set org.gnome.desktop.interface gtk-theme "$name" || return 1
  echo "GTK's theme: $(GSETTINGS_BACKEND=keyfile gsettings get org.gnome.desktop.interface gtk-theme)"
}

theme_probe() {
  local shots="$out/theme-probe" probe_root="$work/theme-root" probe_projects="$work/theme-projects"
  local instance="${suffix}h" part script socket system_pid
  mkdir -p "$shots/lan" "$probe_projects" || return 1
  install -d -m 0700 "$probe_root" "$probe_root/config" || return 1
  printf 'config_version = 1\nprojects_root = "%s"\n' "$probe_projects" \
    >"$probe_root/config/config.toml" || return 1

  echo "Theme probe of commit ${GITHUB_SHA:-unknown}"
  dpkg-query -W -f '${Package} ${Version}\n' libwebkit2gtk-4.1-0 libgtk-3-0t64 weston \
    gsettings-desktop-schemas 2>&1 || true
  echo "enable-animations: $(GSETTINGS_BACKEND=keyfile \
    gsettings get org.gnome.desktop.interface enable-animations 2>&1)"
  # The first window starts dark: its system states no preference, and GTK's theme agrees.
  theme_probe_gtk dark || echo "GTK's theme cannot be set here; only the window's message changes"

  # The runner's cleanup stops this core: the display suite starts no other one of its own.
  "$core" --service --test-loopback "$probe_root/port.json" --test-origin http://127.0.0.1 \
    --test-root "$probe_root" --test-instance "$instance" >"$shots/core.log" 2>&1 &
  core_pid=$!
  for ((i = 0; i < 300; i++)); do
    [[ ! -s $probe_root/port.json ]] || break
    kill -0 "$core_pid" 2>/dev/null || break
    sleep 0.1
  done
  if [[ ! -s $probe_root/port.json ]]; then
    echo "The core of the theme probe did not serve within 30 s" >&2
    tail -n 20 "$shots/core.log" >&2
    return 1
  fi

  theme_probe_system "$shots" >"$shots/system.log" 2>&1 &
  system_pid=$!
  for part in 1 2 3; do
    script="$work/theme-probe-$part.js"
    {
      printf 'globalThis.ADE_THEME_PROBE = %s;\n' "$part"
      cat "$repo/ui/e2e/desktop/theme-probe.js" "$ADE_E2E_SCRIPT"
    } >"$script"
    socket="ade-e2e-theme-$part"
    if ! start_weston 1440 900 "$socket"; then
      echo "Weston could not start for the theme probe" >&2
      status=1
      break
    fi
    window "$shots/window-$part.log" env -u DISPLAY "${russian[@]}" GSETTINGS_BACKEND=keyfile \
      ADE_E2E_OUT="$shots" ADE_E2E_ROOT="$probe_root" ADE_E2E_INSTANCE="$instance" \
      ADE_E2E_SCRIPT="$script" ADE_E2E_SHOT="$repo/scripts/desktop-shot.sh" \
      WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland "$desktop"
    stop_weston
  done
  kill "$system_pid" 2>/dev/null || true
  wait "$system_pid" 2>/dev/null || true
  cat "$shots/system.log"
  return "$status"
}
