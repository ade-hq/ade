#!/usr/bin/env bash
# Run as the guest agent in a disposable guest, without a GitHub registration.
set -euo pipefail
if [[ $EUID == 0 ]]; then
  exec runuser -u runner -- "$0" "$@"
fi
uid=$(id -u)
export XDG_RUNTIME_DIR=/run/user/$uid
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
sudo -n true
if [[ ${1:-} == --lan ]]; then
  target=$(sudo -n cat /run/ci-probe-lan)
  status=0
  timeout 4 bash -c 'exec 3<>"/dev/tcp/$1/443"' bash "$target" 2>/dev/null || status=$?
  if (( status != 1 )); then
    echo 'LAN isolation check did not observe an active refusal.' >&2
    exit 1
  fi
  echo 'The supervisor refused a connection to another LAN machine.'
fi
systemctl --user show --property=Version --value >/dev/null
echo 'Passwordless sudo and systemd user bus work'

sudo -n sysctl -qw kernel.apparmor_restrict_unprivileged_userns=0
bwrap --unshare-user --unshare-pid --ro-bind / / --proc /proc /bin/true
echo 'Bubblewrap starts user and PID namespaces'

scratch=$(mktemp -d)
weston_pid=
xvfb_pid=
cleanup() {
  if [[ -n $weston_pid ]]; then kill "$weston_pid" 2>/dev/null || true; fi
  if [[ -n $xvfb_pid ]]; then kill "$xvfb_pid" 2>/dev/null || true; fi
  if mountpoint -q "$scratch/merged"; then fusermount3 -u "$scratch/merged"; fi
  rm -rf -- "$scratch"
}
trap cleanup EXIT
mkdir "$scratch"/{lower,upper,work,merged}
printf 'mounted\n' >"$scratch/lower/receipt"
timeout 10 fuse-overlayfs -o "lowerdir=$scratch/lower,upperdir=$scratch/upper,workdir=$scratch/work" "$scratch/merged"
[[ $(cat "$scratch/merged/receipt") == mounted ]]
echo 'FUSE overlay mounts and reads a file'

weston --backend=headless --socket=ci-smoke --log="$scratch/weston.log" &
weston_pid=$!
Xvfb -displayfd 3 -screen 0 640x480x24 3>"$scratch/display" >"$scratch/xvfb.log" 2>&1 &
xvfb_pid=$!
deadline=$((SECONDS + 10))
until [[ -S $XDG_RUNTIME_DIR/ci-smoke && -s $scratch/display ]]; do
  if (( SECONDS >= deadline )); then
    cat "$scratch/weston.log" "$scratch/xvfb.log" >&2
    exit 1
  fi
  sleep 0.2
done
echo 'Weston and Xvfb both listen'
