#!/usr/bin/env bash
# Run as root on the virtualization host. The configuration is operator-owned.
set -euo pipefail
[[ $EUID == 0 && $# == 1 ]] || { echo 'Usage: provision.sh CONFIG (as root)' >&2; exit 2; }
# shellcheck source=/dev/null
. "$1"
: "${BACKEND:?}" "${VM_NAME:?}" "${VM_DIR:?}" "${VCPUS:?}" "${RAM_MIB:?}" "${DISK_GIB:?}"
[[ $VM_NAME =~ ^[a-z][a-z0-9-]+$ && $VM_DIR == /* && -d $VM_DIR && ! -L $VM_DIR ]]
[[ $VCPUS =~ ^[1-9][0-9]*$ && $RAM_MIB =~ ^[1-9][0-9]*$ && $DISK_GIB =~ ^[1-9][0-9]*$ ]]
(( DISK_GIB <= 230 ))
umask 077
cd "$VM_DIR"
exec 9>provision.lock
flock -n 9
available=$(df -B1 --output=avail . | tail -n 1)

case $BACKEND in
  qemu)
    (( VCPUS <= 16 && RAM_MIB <= 22888 ))
    (( available > 100000000000 + DISK_GIB * 1073741824 + 3000000000 ))
    [[ ! -e outer.qcow2 ]]
    command -v qemu-system-x86_64 qemu-img xorriso >/dev/null
    ;;
  proxmox)
    : "${VM_ID:?}" "${VM_STORAGE:?}" "${VM_BRIDGE:?}" "${ISO_PATH:?}" "${ISO_VOLUME:?}"
    (( VCPUS <= 32 && RAM_MIB <= 45776 ))
    [[ $VM_ID =~ ^[1-9][0-9]+$ && ! -e $ISO_PATH ]]
    pvesh get /cluster/resources --type vm --output-format json |
      jq -e --argjson id "$VM_ID" --arg name "$VM_NAME" 'all(.[]; .vmid != $id and .name != $name)' >/dev/null
    free_kib=$(pvesm status --storage "$VM_STORAGE" | awk -v name="$VM_STORAGE" '$1 == name && $3 == "active" {print $6}')
    (( free_kib > DISK_GIB * 1048576 ))
    ip link show "$VM_BRIDGE" >/dev/null
    ;;
  *) echo 'Unknown virtualization backend' >&2; exit 2 ;;
esac

# Canonical's published checksum for this dated Ubuntu 24.04 image.
image=noble-20261215.qcow2
image_hash=8b30889c4dd7210ebb9a875fb57ea0a678064afcbeea2c73fc921352dacf8757
tmp=$(mktemp -d "$VM_DIR/.provision.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
if [[ ! -f $image ]]; then
  curl --fail --silent --show-error --location --proto '=https' --retry 2 \
    https://cloud-images.ubuntu.com/noble/20261215/noble-server-cloudimg-amd64.img -o "$tmp/image"
  printf '%s  %s\n' "$image_hash" "$tmp/image" | sha256sum -c --status
  mv "$tmp/image" "$image"
fi
printf '%s  %s\n' "$image_hash" "$image" | sha256sum -c --status

printf 'instance-id: ci-supervisor\nlocal-hostname: ci-supervisor\n' >"$tmp/meta-data"
cat >"$tmp/user-data" <<'CLOUD'
#cloud-config
hostname: ci-supervisor
manage_etc_hosts: true
ssh_pwauth: false
ssh_publish_hostkeys:
  enabled: false
ssh:
  emit_keys_to_console: false
disable_root: true
users: []
apt:
  preserve_sources_list: true
package_update: true
packages:
  - qemu-guest-agent
  - nftables
  - qemu-system-x86
  - qemu-utils
  - genisoimage
  - curl
  - jq
  - ca-certificates
bootcmd:
  - [sed, -i, 's|http://|https://|g', /etc/apt/sources.list.d/ubuntu.sources]
runcmd:
  - [systemctl, start, qemu-guest-agent]
CLOUD

case $BACKEND in
  qemu)
    xorriso -as mkisofs -quiet -output supervisor.iso -volid cidata -joliet -rock \
      "$tmp/meta-data" "$tmp/user-data"
    qemu-img create -f qcow2 -F qcow2 -b "$VM_DIR/$image" outer.qcow2 "${DISK_GIB}G"
    ;;
  proxmox)
    genisoimage -quiet -output "$tmp/supervisor.iso" -volid cidata -joliet -rock \
      "$tmp/meta-data" "$tmp/user-data"
    install -m 0644 "$tmp/supervisor.iso" "$ISO_PATH"
    qm create "$VM_ID" --name "$VM_NAME" --description 'Disposable Linux CI guest supervisor' \
      --cores "$VCPUS" --memory "$RAM_MIB" --balloon "$RAM_MIB" --cpu host --cpuunits 30 \
      --net0 "virtio,bridge=$VM_BRIDGE" --scsihw virtio-scsi-single --agent 1 \
      --ide2 "$ISO_VOLUME,media=cdrom" --ostype l26 --onboot 0
    [[ $(qm config "$VM_ID" | sed -n 's/^name: //p') == "$VM_NAME" ]]
    qm disk import "$VM_ID" "$VM_DIR/$image" "$VM_STORAGE" --format raw --target-disk scsi0
    qm disk resize "$VM_ID" scsi0 "${DISK_GIB}G"
    qm set "$VM_ID" --boot order=scsi0
    ;;
esac
