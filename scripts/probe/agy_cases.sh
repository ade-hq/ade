#!/usr/bin/env bash
# Runs the eight cases of agy_turns.py with one version, four at a time, each in its own home.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1 version=$2
probe=$(dirname "$(readlink -f "$0")")/agy_turns.py
agy=$scratch/agy/$version/antigravity
mkdir "$scratch/out" "$scratch/version-home"
said=$(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$agy" --version)
[[ $said == "$version" ]] || { echo "SETUP: $version says $said"; exit 1; }
# shellcheck disable=SC2016 # the inner shell expands these
seq 1 8 | xargs -P 4 -I{} sh -c \
  'timeout 200 "$1/venv/bin/python" -u "$2" "$3" "$1" "$4" {} > "$1/out/{}.txt" 2>&1 || true' - "$scratch" "$probe" "$agy" "$version"
grep -h '^RESULT' "$scratch"/out/*.txt || true
cat "$scratch"/out/*.txt
[[ $(grep -lx 'RAN TO ITS END' "$scratch"/out/*.txt | wc -l) == 8 ]]
