#!/usr/bin/env bash
set -euo pipefail
[[ $EUID == 0 ]] || { echo 'Run as root on the CI VM' >&2; exit 1; }
[[ $(uname -m) == x86_64 ]] || { echo 'Expected x86_64' >&2; exit 1; }
# shellcheck disable=SC1091
. /etc/os-release
[[ $ID == fedora && $VERSION_ID == 44 ]] || { echo 'Expected Fedora 44' >&2; exit 1; }
# The stand machine names the IPv4 network that may open the stand, for
# example 10.0.0.0/24; the other runners pass --without-stand.
case $#:${1:-} in
  1:--without-stand) stand_packages=() ;;
  1:*) stand_packages=(caddy firewalld); stand_network=$1 ;;
  *) echo 'Usage: provision.sh <stand LAN in IPv4 CIDR form> | --without-stand' >&2; exit 2 ;;
esac
if (( ${#stand_packages[@]} )) && [[ ! $stand_network =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}/[0-9]{1,2}$ ]]; then
  echo 'Usage: provision.sh <stand LAN in IPv4 CIDR form> | --without-stand' >&2; exit 2
fi

# Release artifacts and SHA-256 values are documented in README.md.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fetch() {
  local url=$1 sum=$2 file=$3
  curl --fail --location --silent --show-error "$url" -o "$file"
  echo "$sum  $file" | sha256sum --check --status || { echo "Checksum failed: $url" >&2; exit 1; }
}
echo 'Installing Fedora build, display and container packages'
dnf install -y webkit2gtk4.1-devel gtk3-devel libsoup3-devel librsvg2-devel gnome-keyring \
  openssl-devel libappindicator-gtk3-devel patchelf gcc gcc-c++ make pkgconf-pkg-config \
  glib2-devel cairo-devel pango-devel gdk-pixbuf2-devel alsa-lib-devel \
  weston xorg-x11-server-Xvfb podman mingw64-gcc mingw64-gcc-c++ git curl unzip tar xz \
  libxdo-devel file wget clang llvm xorg-x11-xauth policycoreutils-python-utils jq "${stand_packages[@]}"
if ! id runner >/dev/null 2>&1; then
  useradd --create-home --shell /bin/bash runner
  echo 'Created runner user without sudo privileges'
else
  echo 'runner user already exists; existing privileges are not changed'
fi
# Refuse an existing privileged runner instead of silently altering its access.
if id -nG runner | grep -qwE 'wheel|sudo'; then
  echo 'runner is in a privileged group; resolve before provisioning' >&2; exit 1
fi
if (( ${#stand_packages[@]} )); then
  install -d -o runner -g runner -m 0755 /srv/ade-stand
  if selinuxenabled; then
    if semanage fcontext -l -C | grep -Fq '/srv/ade-stand(/.*)?'; then
      semanage fcontext -m -t httpd_sys_content_t '/srv/ade-stand(/.*)?'
    else
      semanage fcontext -a -t httpd_sys_content_t '/srv/ade-stand(/.*)?'
    fi
    restorecon -RF /srv/ade-stand
  fi
  systemctl enable --now firewalld
  firewall-cmd --permanent --add-rich-rule="rule family=\"ipv4\" source address=\"$stand_network\" port port=\"8080\" protocol=\"tcp\" accept"
  firewall-cmd --reload
  cat > /etc/caddy/Caddyfile <<'CADDY'
:8080 {
  header X-Robots-Tag "noindex, nofollow"
  header Cache-Control "no-cache"
  root * /srv/ade-stand
  file_server
}
CADDY
  systemctl enable --now caddy
  systemctl reload caddy
fi
# Allocate non-overlapping subordinate ranges when useradd did not create them.
runner_uid=$(id -u runner)
for kind in uid gid; do
  file=/etc/sub$kind
  if awk -F: -v uid="$runner_uid" '($1 == "runner" || $1 == uid) && $2 ~ /^[0-9]+$/ && $3 ~ /^[0-9]+$/ && $3 >= 65536 { found=1 } END { exit !found }' "$file"; then
    echo "runner already has a subordinate $kind range"
    continue
  fi
  start=$(awk -F: 'BEGIN { max=100000 } $2 ~ /^[0-9]+$/ && $3 ~ /^[0-9]+$/ && $2 + $3 > max { max=$2 + $3 } END { printf "%.0f", max }' "$file")
  end=$((start + 65535))
  (( end <= 4294967295 )) || { echo "No subordinate $kind range available" >&2; exit 1; }
  if [[ $kind == uid ]]; then
    usermod --add-subuids "$start-$end" runner
  else
    usermod --add-subgids "$start-$end" runner
  fi
  echo "Added subordinate $kind range for runner"
done
loginctl enable-linger runner
echo 'Enabled lingering for runner'
fetch https://github.com/gitleaks/gitleaks/releases/download/v8.30.1/gitleaks_8.30.1_linux_x64.tar.gz 551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb "$work/gitleaks.tar.gz"
tar -xzf "$work/gitleaks.tar.gz" -C "$work" gitleaks
install -m 0755 "$work/gitleaks" /usr/local/bin/gitleaks
fetch https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c "$work/deny.tar.gz"
tar -xzf "$work/deny.tar.gz" -C "$work" --strip-components=1 cargo-deny-0.22.3-x86_64-unknown-linux-musl/cargo-deny
install -m 0755 "$work/cargo-deny" /usr/local/bin/cargo-deny
fetch https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64.zip 94559b3b528995a49452f9f2404cec74f2efd7d06e0a000a8cd214b02c3666eb "$work/bun.zip"
unzip -q "$work/bun.zip" -d "$work"
install -m 0755 "$work/bun-linux-x64/bun" /usr/local/bin/bun
fetch https://static.rust-lang.org/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 "$work/rustup-init"
install -d -m 0755 /usr/local/lib/ade
install -m 0755 "$work/rustup-init" /usr/local/lib/ade/rustup-init
runuser -u runner -- /usr/local/lib/ade/rustup-init -y --no-modify-path --default-toolchain none
echo 'Installed pinned gitleaks, cargo-deny, Bun and rustup for runner'
