#!/usr/bin/env bash
# Records every scenario of agy_record.py three times with one version, six at a time, each in its
# own home.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1 version=$2
record=$(dirname "$(readlink -f "$0")")/agy_record.py
agy=$scratch/agy/$version/antigravity
mkdir "$scratch/out" "$scratch/version-home"
said=$(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$agy" --version)
[[ $said == "$version" ]] || { echo "SETUP: $version says $said"; exit 1; }
# shellcheck disable=SC2016 # the inner shell expands these
{ echo quota_429 1; for take in 1 2 3; do printf '%s '"$take"'\n' plain tool_approval clear cancel thinking unknown_resume auth_401; done; } |
  xargs -P 6 -L 1 sh -c \
    'timeout 420 python3 -I -u "$0" run "$1" "$2" "$3" "$4" > "$2/out/$4-$3.txt" 2>&1 || echo "FAILED $3 $4" >> "$2/failed"' \
    "$record" "$agy" "$scratch"
tail -n 5 "$scratch"/out/*.txt
[[ ! -e $scratch/failed ]] || { cat "$scratch/failed"; exit 1; }
for take in 1 2 3; do python3 -I "$record" join "$scratch" "$take"; done
