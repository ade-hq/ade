#!/usr/bin/env bash
# Keeps the files of the Rust tests in memory: a tmpfs of its own at /tmp/t, and TMPDIR there for the
# steps that follow. The Linux unit jobs of quick.yml and gate.yml call it before their tests.
#
# Without the mount the job stops: on the disk the tests would run all the same, and nobody would
# notice that this is gone.
set -euo pipefail

folder=/tmp/t
size=4g

mkdir -m 700 "$folder"
sudo mount -t tmpfs -o "size=$size,mode=700,uid=$(id -u),gid=$(id -g)" tmpfs "$folder"
if [[ $(findmnt -no FSTYPE --mountpoint "$folder") != tmpfs || ! -w $folder ]]; then
  echo "::error::$folder is no tmpfs that the tests can write to" >&2
  exit 1
fi
findmnt --mountpoint "$folder"
echo "TMPDIR=$folder" >> "$GITHUB_ENV"
