#!/usr/bin/env bash
# Probe (ADE-734), never merged.
set -uo pipefail
samples="$RUNNER_TEMP/shm.txt"
# Every process with a file, a folder, a program or a mapping under /tmp/t, and the mounts below it.
holders() {
  echo "PROBE734 entries $1: $(sudo find /tmp/t -mindepth 1 -maxdepth 2 -printf '%y %P %TT; ' | cut -c1-600)"
  echo "PROBE734 mounts $1: $(findmnt -rno TARGET | grep -c '^/tmp/t')"
  sudo bash -c 'for p in /proc/[0-9]*; do
    held=$( (readlink "$p"/cwd "$p"/root "$p"/exe "$p"/fd/*; grep -o "/tmp/t/.*" "$p/maps") 2>/dev/null | grep "^/tmp/t" | sort -u | head -4 | tr "\n" " ")
    [ -z "$held" ] || echo "PROBE734 holder pid ${p#/proc/} $(ps -o ppid=,etimes=,comm= -p "${p#/proc/}") | $(tr "\0" " " < "$p/cmdline" | cut -c1-200) | $held"
  done'
  echo "PROBE734 holders $1: end"
}
case "$1" in
sample)
  while sleep 1; do
    used=$(df -k --output=used /tmp/t | tail -1)
    free=$(awk '/^MemAvailable/ {print $2}' /proc/meminfo)
    echo "$(date +%T) ${used// /} $free $(pgrep -c rustc)"
  done
  ;;
report)
  # In MiB: the folder's peak with the free memory at that moment, and the least free memory.
  awk 'NF == 4 {n++
      if ($2 > peak) {peak = $2; at = $1; beside = $3}
      if (!least || $3 < least) {least = $3; when = $1; held = $2; rustc = $4}
      if ($4 == 0 && (!run || $3 < run)) {run = $3; ran = $1}}
    END {printf "PROBE734 %d samples; folder peak %.0f MiB at %s with %.0f MiB free; least free %.0f MiB at %s with folder %.0f MiB and %d rustc; least free without rustc %.0f MiB at %s\n",
      n, peak/1024, at, beside/1024, least/1024, when, held/1024, rustc, run/1024, ran}' "$samples"
  echo "PROBE734 left in the folder: $(du -sm "$TMPDIR" | cut -f1) MiB, $(find "$TMPDIR" -mindepth 1 -maxdepth 1 | wc -l) entries"
  free -m
  ;;
holders)
  holders "$2"
  if sudo umount /tmp/t; then echo "PROBE734 umount $2: free"; else echo "PROBE734 umount $2: busy"; fi
  ;;
refused)
  # Without the mount the step has to be red and to set nothing.
  env=$(mktemp); mkdir -p "$RUNNER_TEMP/no"
  printf '#!/bin/sh\nexit %s\n' "$2" > "$RUNNER_TEMP/no/sudo"; chmod +x "$RUNNER_TEMP/no/sudo"
  PATH="$RUNNER_TEMP/no:$PATH" GITHUB_ENV=$env bash scripts/ci/tests-in-memory.sh; status=$?
  echo "PROBE734 mount answers $2 and does not mount: step exits $status, sets '$(cat "$env")'"
  rmdir /tmp/t; [[ $status != 0 && ! -s $env ]]
  ;;
stall)
  bin=$(find "$PWD/target/debug" -type f -perm -u+x -name 'conformance-*' -printf '%T@ %p\n' | sort -n | tail -1 | cut -d' ' -f2)
  echo "PROBE734 binary $bin"
  find "$PWD/target/debug" -type f -perm -u+x \( -name 'ade-core*' -o -name 'ade-replay*' \) -printf 'PROBE734 size %k KiB %f\n' | sort -u
  command -v dmsetup >/dev/null || sudo apt-get install -y dmsetup >/dev/null
  truncate -s 1G "$RUNNER_TEMP/disk.img"
  loop=$(sudo losetup -f --show "$RUNNER_TEMP/disk.img")
  sudo dmsetup create probe734 --table "0 $(sudo blockdev --getsz "$loop") linear $loop 0"
  sudo mkfs.ext4 -q /dev/mapper/probe734
  # The default folder of the tests' files is now on a disk that can be stopped.
  sudo umount /tmp/t && rmdir /tmp/t || exit 1
  sudo mount /dev/mapper/probe734 /tmp && sudo chmod 1777 /tmp
  # The setting itself on top of it, as in the job.
  GITHUB_ENV=/dev/null bash scripts/ci/tests-in-memory.sh || exit 1
  cases() { (cd crates/ade-core && "$@" "$bin" accounts_registry::antigravity_) 2>&1; }
  wrong=0
  check() { # <what> <expected: ok|FAILED> <output>
    result=$(grep -o 'test result: [A-Za-z]*\. [0-9]* passed; [0-9]* failed' <<<"$3")
    opening=$(grep 'did not finish initialization' <<<"$3" | grep -c '"state":"opening"')
    echo "PROBE734 $1: $result, $opening on opening"
    [[ $result == "test result: $2."* ]] || { wrong=1; tail -30 <<<"$3" | cut -c1-300; }
  }
  stopped() {
    sync -f /tmp
    sudo dmsetup suspend --noflush --nolockfs probe734
    (sleep 9; sudo dmsetup resume probe734) &
    output=$(cases "$@")
    wait
  }
  check "disk runs, default folder" ok "$(cases env -u TMPDIR)"
  for round in 1 2; do
    stopped env -u TMPDIR
    check "disk stopped, default folder, round $round" FAILED "$output"
    stopped env "TMPDIR=$TMPDIR"
    check "disk stopped, folder in memory, round $round" ok "$output"
  done
  holders "after the proof"
  sudo umount -l /tmp/t; sudo umount -l /tmp; bash scripts/ci/tests-in-memory.sh || exit 1
  exit $wrong
  ;;
esac
