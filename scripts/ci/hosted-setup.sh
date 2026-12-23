#!/usr/bin/env bash
# Prepares a GitHub-hosted runner for the gate (.github/workflows/gate.yml): the same pinned
# tools the maintainers' CI machines had, checked against their SHA-256, and on Ubuntu the system
# packages the builds and the desktop runs need.
#
#   bash scripts/ci/hosted-setup.sh <step>...
#   bash scripts/ci/hosted-setup.sh package-key <step>...
#
# The second form installs nothing. It names the entry of GitHub's cache that holds the Ubuntu
# packages of these steps, for the restore step that follows it (outputs `list` and `week`).
#
# Steps:
#   bun          Bun 1.4.5 for this OS and CPU
#   gitleaks     gitleaks 8.30.1 (Linux)
#   cargo-deny   cargo-deny 0.22.3 (Linux)
#   build        Tauri's build libraries (Ubuntu)
#   cross        MinGW, Clang and LLVM for the Windows GNU and macOS cross checks (Ubuntu)
#   display      Weston and Xvfb for the desktop window runs (Ubuntu)
#   keyring      GNOME Keyring and the D-Bus tools the secret-store tests start (Ubuntu)
#   sandbox      Bubblewrap and the filtered Secret Service proxy for worktree tests (Ubuntu)
#   locales      the Russian, Thai and US English locales the desktop runs switch between (Ubuntu)
#   user-bus     a systemd user manager and session bus for the runner account (Ubuntu)
#   fedora       in the Fedora container of the RPM job: the build packages, rpm-build and a
#                pinned rustup; run it before bun
#
# Tools go to $RUNNER_TEMP/ade-tools/bin, which is added to the job's PATH.
set -euo pipefail

[[ -n ${RUNNER_TEMP:-} && -n ${GITHUB_PATH:-} ]] || {
  echo 'Run this on a GitHub Actions runner' >&2
  exit 1
}
tools="$RUNNER_TEMP/ade-tools"
if command -v cygpath >/dev/null; then # Git Bash on Windows
  tools=$(cygpath -u "$tools")
fi
bin="$tools/bin"
mkdir -p "$bin"
if command -v cygpath >/dev/null; then
  cygpath -w "$bin" >>"$GITHUB_PATH"
else
  echo "$bin" >>"$GITHUB_PATH"
fi
export PATH="$bin:$PATH"

os=$(uname -s)
arch=$(uname -m)

fetch() {
  local url=$1 sum=$2 file=$3
  curl --fail --location --silent --show-error --retry 3 --proto '=https' "$url" -o "$file"
  local have
  if command -v sha256sum >/dev/null; then
    have=$(sha256sum "$file" | cut -d' ' -f1)
  else
    have=$(shasum -a 256 "$file" | cut -d' ' -f1)
  fi
  [[ $have == "$sum" ]] || {
    echo "Checksum failed: $url" >&2
    exit 1
  }
}

linux_only() {
  [[ $os == Linux && $arch == x86_64 ]] || {
    echo "Step $1 is for x86_64 Linux" >&2
    exit 1
  }
}

# The runner image points apt at this list: Azure's Ubuntu mirror with priority 1, then
# archive.ubuntu.com and security.ubuntu.com. apt asks the lowest number first and goes on to the
# next mirror only when a request fails, so a mirror that stalls is asked again and again.
mirror_list=/etc/apt/apt-mirrors.txt

# The mirrors of that list in the order apt asks them.
mirror_order() {
  awk -F'\t' 'NF && !/^#/ {
    priority = 999999
    if (match($2, /priority:[0-9]+/)) priority = substr($2, RSTART + 9, RLENGTH - 9)
    print priority "\t" $1
  }' "$mirror_list" | sort -n | cut -f2 | paste -sd' '
}

# Runs one apt-get command up to three times. $2 holds the time limit of each attempt in seconds;
# the limit is inside sudo, so apt-get itself ends and frees its lock. After an attempt that
# reached its limit, the mirror with priority 1 moves behind the others.
apt_attempts() {
  local what=$1 limit status reason attempt=0
  local -a limits
  read -ra limits <<<"$2"
  shift 2
  for limit in "${limits[@]}"; do
    attempt=$((attempt + 1))
    [[ ! -f $mirror_list ]] ||
      echo "apt $what, attempt $attempt: limit $limit s, mirrors in order: $(mirror_order)"
    status=0
    apt_part "$what, attempt $attempt" \
      sudo timeout --kill-after=10s "${limit}s" apt-get "$@" || status=$?
    [[ $status -ne 0 ]] || return 0
    reason="apt-get failed with exit status $status"
    if [[ $status -eq 124 || $status -eq 137 ]]; then
      reason="time limit reached (exit status $status)"
      [[ ! -f $mirror_list ]] || sudo sed -i 's/priority:1$/priority:4/' "$mirror_list"
    fi
    echo "apt $what, attempt $attempt: $reason" >&2
  done
  return "$status"
}

# One part of apt_install. apt's output goes to a file, shown only in its last lines on failure;
# errors go to the job log. Prints the seconds and returns the command's status.
apt_part() {
  local what=$1 log="$tools/apt.log" start=$SECONDS status=0
  shift
  "$@" >"$log" || status=$?
  echo "apt $what: $((SECONDS - start)) s"
  local hosts
  hosts=$(sed -nE 's#^(Get|Hit|Ign|Err):[0-9]+ (https?://[^/ ]+).*#\2#p' "$log" | sort -u | paste -sd' ')
  [[ -z $hosts ]] || echo "apt $what: asked $hosts"
  [[ $status -eq 0 ]] || tail -n 20 "$log"
  return "$status"
}

# The Ubuntu packages of a job in GitHub's cache. The workflow restores this folder before the
# install and saves it on main.
package_dir="$RUNNER_TEMP/ade-packages"
restore_start="$tools/package-restore-start"

# One entry per package list and Ubuntu release. GitHub never overwrites an entry, so the week is
# part of its key: a new week starts from the newest older entry of the same list.
name_package_entry() {
  local release sum
  release=$(. /etc/os-release && echo "$VERSION_ID")
  sum=$(printf '%s\n' "$@" | LC_ALL=C sort -u | sha256sum)
  package_list="apt-ubuntu-$release-${sum:0:16}"
  package_week=$(date -u +%G-W%V)
}

# Gives apt the restored files that fit. apt checks the hash of what it downloads, but only the
# size of a file it finds in its archives, so each file is first compared with the SHA-256 in
# apt's signed index. A file that does not fit stays out, and apt downloads that package. Nothing
# that goes wrong here fails the job: apt then downloads everything, as with a miss.
reuse_packages() {
  local archives=$1 uris=$2 restored=$3 start=$SECONDS state=miss
  local uri name size hash sums='' bytes=0 fit_bytes=0
  local -A sizes=()
  local -a fit=()
  package_entry=''
  [[ ! -f $package_dir/entry ]] || package_entry=$(<"$package_dir/entry") || package_entry=''
  if [[ $package_entry == "$package_list-$package_week" ]]; then
    state=hit
  elif [[ -n $package_entry ]]; then
    state="older entry $package_entry"
  fi
  while read -r uri name size hash; do
    [[ $uri == \'* ]] || continue
    sizes[$name]=$size
    bytes=$((bytes + size))
    sums+="${hash#SHA256:}  $name"$'\n'
  done < <(printf '%s\n' "$uris")
  package_files=("${!sizes[@]}")
  mapfile -t fit < <(cd "$package_dir" 2>/dev/null &&
    LC_ALL=C sha256sum --check --ignore-missing 2>/dev/null <<<"$sums" | sed -n 's/: OK$//p')
  if [[ ${#fit[@]} -gt 0 ]] &&
    ! sudo install -o root -g root -m 0644 -t "$archives" "${fit[@]/#/$package_dir/}"; then
    sudo rm -f "${fit[@]/#/$archives}" || true
    state='miss (the restored packages could not be copied to apt)'
    fit=()
  fi
  for name in "${fit[@]}"; do
    fit_bytes=$((fit_bytes + ${sizes[$name]}))
  done
  echo "Package cache: $state, ${#fit[@]} of ${#package_files[@]} packages fit" \
    "($((fit_bytes / 1000000)) of $((bytes / 1000000)) MB)," \
    "restored in $restored s, checked in $((SECONDS - start)) s"
}

# Leaves in the folder what this job installs, for the save step: the packages alone, without
# apt's lock and partial downloads or the older versions of the restored entry. If that fails, the
# folder goes, so that the save step finds nothing to store, and the install goes on.
keep_packages() {
  local archives=$1 error
  [[ $package_entry != "$package_list-$package_week" && ${#package_files[@]} -gt 0 ]] || return 0
  if ! error=$({
    rm -rf "$package_dir" && mkdir "$package_dir" &&
      cp "${package_files[@]/#/$archives}" "$package_dir" &&
      echo "$package_list-$package_week" >"$package_dir/entry"
  } 2>&1); then
    rm -rf "$package_dir" || true
    echo "Package cache: the entry is not saved: ${error%%$'\n'*}"
  fi
}

apt_install() {
  linux_only apt
  # Set only in a job with the cache steps; without them apt downloads everything.
  local restored=''
  [[ ! -f $restore_start ]] || restored=$((EPOCHSECONDS - $(<"$restore_start")))
  local ubuntu_sources=/etc/apt/sources.list.d/ubuntu.sources
  local -a sources=(-o "Dir::Etc::sourcelist=$ubuntu_sources" -o Dir::Etc::sourceparts=-)
  echo 'Runner apt sources before restriction:'
  grep -rh '^deb\|^URIs' /etc/apt/sources.list /etc/apt/sources.list.d/
  echo 'Active apt sources for ADE:'
  grep -h '^deb\|^URIs' "$ubuntu_sources"
  apt_attempts update '60 60 60' "${sources[@]}" -o APT::Update::Error-Mode=any update || {
    echo 'apt could not update the package lists in 3 attempts' >&2
    exit 1
  }
  # Not -qq: the last lines of a failed download then show what it was fetching.
  local -a install=("${sources[@]}" install -y -q --no-install-recommends)
  local archives='' uris
  if [[ -n $restored ]]; then
    name_package_entry "$@"
    eval "$(apt-config shell archives Dir::Cache::archives/d)"
    # An error here comes back in the download below, which reports it.
    uris=$(sudo apt-get "${install[@]}" -o Acquire::ForceHash=SHA256 --print-uris "$@") || uris=''
    reuse_packages "$archives" "$uris" "$restored"
  fi
  # Download alone first: it is safe to stop, and the cache keeps what has arrived. The last
  # attempt has the longest limit, so that a slow download that works still passes. All six limits
  # end before the shortest job limit of 15 minutes, so that the job fails with a reason.
  apt_attempts download '90 90 180' "${install[@]}" --download-only "$@" || {
    echo 'apt could not download the ADE system packages in 3 attempts' >&2
    exit 1
  }
  [[ -z $archives ]] || keep_packages "$archives"
  # No time limit here: a stopped dpkg leaves the system half installed.
  apt_part install \
    sudo DEBIAN_FRONTEND=noninteractive apt-get "${install[@]}" --no-download "$@" || {
    echo "apt could not install the ADE system packages: exit status $?" >&2
    exit 1
  }
  echo 'ADE system packages installed successfully'
}

# Release assets and SHA-256 values as on the maintainers' CI machines; the Windows and macOS
# Bun values are those of the same release's SHASUMS256.txt.
install_bun() {
  local name sum
  case $os/$arch in
    Linux/x86_64)
      name=bun-linux-x64
      sum=94559b3b528995a49452f9f2404cec74f2efd7d06e0a000a8cd214b02c3666eb
      ;;
    Darwin/arm64)
      name=bun-darwin-aarch64
      sum=b5d6bc2e13caf14e57c89661e89efd073ff16165b41bfe43882616410609cd10
      ;;
    MINGW*/x86_64 | MSYS*/x86_64)
      name=bun-windows-x64
      sum=815ab45ec7f549abf87e6869584b506eab088e24225683957b7e150b47d6de30
      ;;
    *)
      echo "No pinned Bun for $os/$arch" >&2
      exit 1
      ;;
  esac
  fetch "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/$name.zip" "$sum" "$tools/bun.zip"
  if command -v unzip >/dev/null; then
    unzip -q -o "$tools/bun.zip" -d "$tools"
  else
    local zip_win dir_win
    zip_win=$(cygpath -w "$tools/bun.zip")
    dir_win=$(cygpath -w "$tools")
    zip_win=${zip_win//\'/\'\'}
    dir_win=${dir_win//\'/\'\'}
    powershell.exe -NoProfile -NonInteractive -Command \
      "\$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath '$zip_win' -DestinationPath '$dir_win' -Force"
  fi
  if [[ -f $tools/$name/bun.exe ]]; then
    cp "$tools/$name/bun.exe" "$bin/bun.exe"
  else
    install -m 0755 "$tools/$name/bun" "$bin/bun"
  fi
  [[ $(bun --version) == 1.4.5 ]] || {
    echo 'ADE requires Bun 1.4.5' >&2
    exit 1
  }
  echo "Bun $(bun --version)"
}

install_gitleaks() {
  linux_only gitleaks
  fetch https://github.com/gitleaks/gitleaks/releases/download/v8.30.1/gitleaks_8.30.1_linux_x64.tar.gz \
    551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb "$tools/gitleaks.tar.gz"
  tar -xzf "$tools/gitleaks.tar.gz" -C "$bin" gitleaks
  gitleaks version
}

install_cargo_deny() {
  linux_only cargo-deny
  fetch https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz \
    f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c "$tools/deny.tar.gz"
  tar -xzf "$tools/deny.tar.gz" -C "$bin" --strip-components=1 \
    cargo-deny-0.22.3-x86_64-unknown-linux-musl/cargo-deny
  cargo-deny --version
}

# Ubuntu's names for the Fedora packages the CI machines install.
build_packages=(libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev
  libayatana-appindicator3-dev libssl-dev libxdo-dev libasound2-dev pkg-config build-essential
  patchelf file)

start_user_bus() {
  linux_only user-bus
  local uid runtime
  uid=$(id -u)
  runtime=/run/user/$uid
  sudo loginctl enable-linger "$(id -un)"
  for ((attempt = 0; attempt < 100; attempt++)); do
    [[ ! -S $runtime/bus ]] || break
    sleep 0.1
  done
  [[ -S $runtime/bus ]] || {
    echo "No user bus at $runtime/bus after 10 s" >&2
    exit 1
  }
  XDG_RUNTIME_DIR=$runtime DBUS_SESSION_BUS_ADDRESS=unix:path=$runtime/bus \
    systemctl --user --no-pager is-system-running || true
  echo "User bus at $runtime/bus"
}

# The RPM job's Fedora container: the CI machines' build packages and their pinned rustup.
install_fedora() {
  [[ -f /etc/fedora-release ]] || {
    echo 'Step fedora is for the Fedora container' >&2
    exit 1
  }
  dnf install -y -q webkit2gtk4.1-devel gtk3-devel libsoup3-devel librsvg2-devel openssl-devel \
    libappindicator-gtk3-devel patchelf gcc gcc-c++ make pkgconf-pkg-config glib2-devel \
    cairo-devel pango-devel gdk-pixbuf2-devel alsa-lib-devel libxdo-devel git curl unzip tar xz \
    file rpm-build
  fetch https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init \
    b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 "$tools/rustup-init"
  chmod 0755 "$tools/rustup-init"
  "$tools/rustup-init" -y --no-modify-path --default-toolchain none
  echo "$HOME/.cargo/bin" >>"$GITHUB_PATH"
}

[[ $# -gt 0 ]] || {
  echo 'Usage: hosted-setup.sh <step>...' >&2
  exit 2
}
package_key=''
if [[ $1 == package-key ]]; then
  linux_only package-key
  package_key=1
  shift
fi
# The system packages of all steps go in one apt run.
packages=()
for step in "$@"; do
  case $step in
    bun | gitleaks | cargo-deny | fedora) ;;
    build) packages+=("${build_packages[@]}") ;;
    cross) packages+=(gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 clang llvm) ;;
    display) packages+=(weston xvfb xauth xdotool) ;;
    keyring) packages+=(gnome-keyring dbus libglib2.0-bin) ;;
    sandbox) packages+=(bubblewrap xdg-dbus-proxy) ;;
    locales) packages+=(locales) ;;
    # The per-user D-Bus socket at /run/user/<uid>/bus.
    user-bus) packages+=(dbus-user-session) ;;
    *)
      echo "Unknown step: $step" >&2
      exit 2
      ;;
  esac
done
if [[ -n $package_key ]]; then
  name_package_entry "${packages[@]}"
  printf 'list=%s\nweek=%s\n' "$package_list" "$package_week" >>"$GITHUB_OUTPUT"
  # The restore step comes next, and the install after it prints how long it took.
  echo "$EPOCHSECONDS" >"$restore_start"
  exit
fi
[[ ${#packages[@]} -eq 0 ]] || apt_install "${packages[@]}"
for step in "$@"; do
  case $step in
    fedora) install_fedora ;;
    bun) install_bun ;;
    gitleaks) install_gitleaks ;;
    cargo-deny) install_cargo_deny ;;
    locales) sudo locale-gen ru_RU.UTF-8 th_TH.UTF-8 en_US.UTF-8 >/dev/null ;;
    sandbox)
      # Ubuntu can block the unprivileged namespaces Bubblewrap needs. Limit
      # the runtime change to this disposable hosted job. Leave AppArmor enabled.
      if [[ -r /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]] &&
        [[ $(< /proc/sys/kernel/apparmor_restrict_unprivileged_userns) != 0 ]]; then
        sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
      fi
      ;;
    user-bus) start_user_bus ;;
  esac
done
