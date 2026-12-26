#!/usr/bin/env bash
set -euo pipefail
[[ $EUID == 0 && $# == 1 ]] || exit 2
# shellcheck source=/dev/null
. "$1"
: "${BACKEND:?}" "${VM_NAME:?}" "${VM_DIR:?}"
case $BACKEND in
  qemu)
    systemd-run --unit="$VM_NAME" --property=CPUWeight=25 --property=IOWeight=25 \
      --property=UMask=0077 --working-directory="$VM_DIR" \
      /usr/bin/bash -c 'exec "$@"' qemu /usr/bin/qemu-system-x86_64 \
      -name ci-supervisor -machine pc,accel=kvm -cpu host \
      -m "${RAM_MIB:?}" -smp "${VCPUS:?}" -display none -serial "file:$VM_DIR/console.log" -monitor none \
      -drive "file=$VM_DIR/outer.qcow2,if=virtio,format=qcow2" \
      -drive "file=$VM_DIR/supervisor.iso,media=cdrom,readonly=on" \
      -nic user,model=virtio-net-pci -device virtio-serial-pci \
      -chardev "socket,path=$VM_DIR/agent.sock,server=on,wait=off,id=agent" \
      -device virtserialport,chardev=agent,name=org.qemu.guest_agent.0
    ;;
  proxmox)
    [[ $(qm config "${VM_ID:?}" | sed -n 's/^name: //p') == "$VM_NAME" ]]
    qm start "$VM_ID"
    ;;
  *) exit 2 ;;
esac
