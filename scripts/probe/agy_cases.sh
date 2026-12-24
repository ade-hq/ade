#!/usr/bin/env bash
# Runs every case of agy_folder.py with each given version, five at a time, each in its own home.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1; shift
probe=$(dirname "$(readlink -f "$0")")/agy_folder.py
mkdir "$scratch/out" "$scratch/version-home"
for version in "$@"; do
  said=$(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$scratch/agy/$version/antigravity" --version)
  [[ $said == "$version" ]] || { echo "SETUP: $version says $said"; exit 1; }
done
# shellcheck disable=SC2016 # the inner shell expands these
for version in "$@"; do for number in $(seq 1 13); do echo "$version $number"; done; done |
  xargs -P 5 -L 1 sh -c 'timeout 150 python3 -I -u "$1" "$2/agy/$3/antigravity" "$2" "$3" "$4" > "$(printf "%s/out/%s-%02d.txt" "$2" "$3" "$4")" 2>&1 || true' - "$probe" "$scratch"
grep -h '^RESULT' "$scratch"/out/*.txt || true
cat "$scratch"/out/*.txt
[[ $(grep -lx 'RAN TO ITS END' "$scratch"/out/*.txt | wc -l) == $((13 * $#)) ]]
