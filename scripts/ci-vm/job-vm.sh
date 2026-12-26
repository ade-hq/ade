#!/usr/bin/env bash
# This script runs inside the dedicated supervisor. It owns one guest slot.
set -euo pipefail
[[ $EUID == 0 && $(hostname) == ci-supervisor && $# == 1 ]] || exit 2
mode=$1
scripts=$(cd "$(dirname "$0")" && pwd)
data=/var/lib/ci-vm
# shellcheck source=/dev/null
. "$data/config"
umask 077
cd "$data"
exec 9>slot.lock
flock -n 9 || { echo 'The CI guest slot is occupied.' >&2; exit 1; }
systemctl is-active -q nftables
nft list chain inet ci_egress forward >/dev/null
[[ -c /dev/kvm ]]
if ip link show ci-job >/dev/null 2>&1; then
  echo 'The CI guest interface is already present.' >&2
  exit 1
fi

image=noble-20261215.qcow2
golden=golden.qcow2
work=$(mktemp -d "$data/guest.XXXXXXXX")
tap_created=false
started=false
readiness_relay=
cleanup() {
  if $started && systemctl is-active -q ci-job-guest.service; then
    systemctl stop ci-job-guest.service || return
  fi
  if [[ -n $readiness_relay ]]; then wait "$readiness_relay" || true; fi
  if $tap_created; then ip link delete ci-job; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

case $mode in
  prepare)
    [[ ! -e $golden ]]
    if [[ ! -f $image ]]; then
      curl -fsSL --proto '=https' --retry 2 \
        https://cloud-images.ubuntu.com/noble/20261215/noble-server-cloudimg-amd64.img -o "$work/image"
      printf '%s  %s\n' 8b30889c4dd7210ebb9a875fb57ea0a678064afcbeea2c73fc921352dacf8757 "$work/image" |
        sha256sum -c --status
      install -m 0644 "$work/image" "$image"
      rm "$work/image"
    fi
    printf '%s  %s\n' 8b30889c4dd7210ebb9a875fb57ea0a678064afcbeea2c73fc921352dacf8757 "$image" |
      sha256sum -c --status
    mkdir "$work/seed"
    cp "$scripts/job-cloud-init.yml" "$work/seed/user-data"
    printf 'instance-id: ci-job-image\nlocal-hostname: ci-job\n' >"$work/seed/meta-data"
    cat >"$work/seed/network-config" <<NET
version: 2
ethernets:
  virtio:
    match:
      macaddress: "52:54:00:10:20:30"
    addresses: [$JOB_ADDRESS/$JOB_PREFIX]
    routes:
      - to: default
        via: $JOB_GATEWAY
    nameservers:
      addresses: [$JOB_DNS]
    dhcp6: false
    accept-ra: false
NET
    genisoimage -quiet -output "$work/seed.iso" -volid cidata -joliet -rock "$work/seed"
    qemu-img create -q -f qcow2 -F qcow2 -b "$data/$image" "$work/disk.qcow2" 100G
    ;;
  run | probe | preflight)
    [[ -f $golden && $(stat -c %a "$golden") == 444 ]]
    qemu-img create -q -f qcow2 -F qcow2 -b "$data/$golden" "$work/disk.qcow2"
    ;;
  *) exit 2 ;;
esac

ip tuntap add dev ci-job mode tap user ci-vmm
tap_created=true
ip address add "$JOB_GATEWAY/$JOB_PREFIX" dev ci-job
ip link set ci-job up
iso=()
if [[ $mode == prepare ]]; then
  iso=(-drive "file=$work/seed.iso,media=cdrom,readonly=on")
fi
chown -R ci-vmm:ci-vmm "$work"
systemd-run --quiet --unit=ci-job-guest --collect --property=User=ci-vmm \
  --property=NoNewPrivileges=yes --property=UMask=0077 \
  /usr/bin/qemu-system-x86_64 -name ci-job -machine pc,accel=kvm -cpu host \
  -m "$JOB_RAM_MIB" -smp "$JOB_CPUS" -display none -monitor none \
  -serial "file:$work/console.log" -drive "file=$work/disk.qcow2,if=virtio,format=qcow2" \
  "${iso[@]}" -netdev tap,id=lan,ifname=ci-job,script=no,downscript=no \
  -device virtio-net-pci,netdev=lan,mac=52:54:00:10:20:30 -device virtio-serial-pci \
  -chardev "socket,path=$work/agent.sock,server=on,wait=off,id=agent" \
  -device virtserialport,chardev=agent,name=org.qemu.guest_agent.0 \
  -sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny
started=true
agent=("$scripts/guest-agent.py" "$work/agent.sock")
deadline=$((SECONDS + 240))
until "${agent[@]}" 2>/dev/null; do
  if ! systemctl is-active -q ci-job-guest || (( SECONDS >= deadline )); then
    if [[ $mode == prepare && -f $work/console.log ]]; then tail -n 25 "$work/console.log" >&2; fi
    echo 'The CI guest did not become ready.' >&2
    exit 1
  fi
  sleep 2
done

if [[ $mode != prepare ]]; then
  tar -c -C "$scripts" launch-runner.sh probe-runtime.sh runner-startup-error.awk probe-listener-network.sh |
    "$scripts/guest-agent.py" --stdin "$work/agent.sock" /bin/tar \
      --no-same-owner -x -C /usr/local/lib/ci-guest
fi

case $mode in
  prepare)
    "$scripts/guest-agent.py" --timeout 120 "$work/agent.sock" /usr/bin/cloud-init status --wait --long
    # The quoted script is evaluated by Bash inside the image guest.
    # shellcheck disable=SC2016
    tar -c -C "$scripts" install-runner.sh admit-push.sh launch-runner.sh runner-admission.patch AdmissionProbe.cs |
      "$scripts/guest-agent.py" --stdin --timeout 1200 "$work/agent.sock" /bin/bash -c '
        set -eo pipefail
        dir=$(mktemp -d)
        trap '\''rm -rf -- "$dir"'\'' EXIT
        tar -x -C "$dir"
        bash "$dir/install-runner.sh" 2>&1 | tee /dev/ttyS0
        touch /etc/cloud/cloud-init.disabled
        sync
      '
    "${agent[@]}" /usr/bin/systemd-run --on-active=2s /usr/bin/systemctl poweroff
    deadline=$((SECONDS + 40))
    while systemctl is-active -q ci-job-guest; do
      (( SECONDS < deadline ))
      sleep 1
    done
    started=false
    install -m 0444 "$work/disk.qcow2" "$golden"
    echo 'Prepared the Ubuntu CI guest image'
    ;;
  run)
    printf '%s\n' "$LAN_PROBE_ADDRESS" |
      "$scripts/guest-agent.py" --stdin "$work/agent.sock" /bin/bash -c \
        'umask 077; cat >/run/ci-probe-lan'
    (
      # Expose readiness while the guest-agent command is still running.
      for marker in 'CI runner readiness: listening' 'CI runner readiness: job started'; do
        until grep -qxF -e "$marker" -e "$marker"$'\r' "$work/console.log" 2>/dev/null; do
          systemctl is-active -q ci-job-guest.service || exit 0
          sleep 1
        done
        # Some supervisors have no serial console attached.
        if ! printf '\n%s\n' "$marker" 2>/dev/null >/dev/ttyS0; then exit 0; fi
      done
    ) </dev/null &
    readiness_relay=$!
    "$scripts/guest-agent.py" --stdin --timeout 2700 \
      "$work/agent.sock" /usr/local/lib/ci-guest/launch-runner.sh
    ;;
  preflight)
    "$scripts/guest-agent.py" --stdin --timeout 120 \
      "$work/agent.sock" /usr/local/lib/ci-guest/launch-runner.sh --preflight
    ;;
  probe)
    bash "$scripts/verify-isolation.sh" "$work/agent.sock"
    "${agent[@]}" /opt/ci-runner/bin/Runner.Worker --probe-admission
    "$scripts/guest-agent.py" --timeout 60 "$work/agent.sock" /usr/local/lib/ci-guest/probe-runtime.sh
    ;;
esac
