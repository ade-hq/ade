#!/usr/bin/env bash
# Cases 7 and 8 of agy_rights.py for each pair FIRST:THEN of versions, three at a time, each in its
# own home: FIRST begins the conversation and THEN resumes it.
# Called in a network namespace that holds only the loopback.
set -euo pipefail
scratch=$1; shift
probe=$(dirname "$(readlink -f "$0")")/agy_rights.py
mkdir "$scratch/out" "$scratch/version-home"
for version in $(printf '%s\n' "$@" | tr ':' '\n' | sort -u); do
  said=$(HOME=$scratch/version-home AGY_CLI_DISABLE_AUTO_UPDATE=true timeout 30 "$scratch/agy/$version/antigravity" --version)
  [[ $said == "$version" ]] || { echo "SETUP: $version says $said"; exit 1; }
done
# shellcheck disable=SC2016 # the inner shell expands these
printf '%s\n' "$@" | sed 's/.*/& 7\n& 8/' | xargs -P 3 -L 1 sh -c \
  'AGY_FIRST=$0/agy/${2%:*}/antigravity timeout 200 "$0/venv/bin/python" -u "$1" "$0/agy/${2#*:}/antigravity" "$0" "$3" > "$0/out/$2-$3.txt" 2>&1 || true' "$scratch" "$probe"
for pair in "$@"; do
  for file in "$scratch/out/$pair"-*.txt; do grep '^COMMAND' "$file" | sed "s/^/PAIR $pair /" || echo "no command: $pair"; done
done
for file in "$scratch"/out/*.txt; do echo "##### ${file##*/}"; cat "$file"; done
[[ $(grep -lx 'RAN TO ITS END' "$scratch"/out/*.txt | wc -l) == $((2 * $#)) ]]
