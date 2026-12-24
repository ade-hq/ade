#!/usr/bin/env bash
# Case 4 of agy_rights.py five times, three at a time, each with its own home and its own stand-in.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1
probe=$(dirname "$(readlink -f "$0")")/agy_rights.py
agy=$scratch/agy/antigravity
mkdir "$scratch/out" "$scratch/version-home"
echo "version: $(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$agy" --version)"
# shellcheck disable=SC2016 # the inner shell expands these
seq 1 5 | xargs -P 3 -I{} sh -c \
  'timeout 240 "$1/venv/bin/python" -u "$2" "$3" "$1" 4 {} > "$1/out/{}.txt" 2>&1 || true' - "$scratch" "$probe" "$agy"
echo "version: $(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$agy" --version)"
grep -h '^RESULT' "$scratch"/out/*.txt || true
for number in $(seq 1 5); do cat "$scratch/out/$number.txt"; done
[[ $(grep -lx 'RAN TO ITS END' "$scratch"/out/*.txt | wc -l) == 5 ]]
