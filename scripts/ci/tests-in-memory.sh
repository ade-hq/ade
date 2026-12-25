#!/usr/bin/env bash
# Keeps the files of the Rust tests in memory: a tmpfs of its own at /tmp/t, and TMPDIR there for the
# steps that follow. The Linux unit jobs of quick.yml and gate.yml call it before their tests.
#
# Why (ADE-734): a new core first writes its store to the disk and waits until it is there. While the
# disk stands still, the core stays on "opening", and a test that gives it 5 s is red without a fault
# of the product. Measured with a disk stopped for 9 s: 4 of 4 cases red on it, 4 of 4 green here.
#
# Not /dev/shm: Rulesync carries no file of a skill whose real path is under /dev.
#
# The size: the fullest job, "loopback and desktop", had 1334 MiB here at its peak, with 13.2 GiB of
# memory free beside it; the others had 16 to 287 MiB. The peak is three cases of sandbox_project.rs
# that copy the debug core (274 MiB) beside each other, at worst about 2.3 GiB together. A full 4 GiB
# would still leave about 10 GiB. While Rust compiles, which takes the most memory, this is empty.
#
# Without the mount the job stops: on the disk the tests would run all the same, and nobody would
# notice that this is gone.
set -euo pipefail

folder=/tmp/t
size=4g

mkdir -m 700 "$folder"
sudo mount -t tmpfs -o "size=$size,mode=700,uid=$(id -u),gid=$(id -g)" tmpfs "$folder"
if ! mountpoint -q "$folder" || [[ $(stat -f -c %T "$folder") != tmpfs || ! -w $folder ]]; then
  echo "::error::$folder is no tmpfs that the tests can write to" >&2
  exit 1
fi
df -h "$folder"
echo "TMPDIR=$folder" >> "$GITHUB_ENV"
