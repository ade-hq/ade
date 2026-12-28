#!/usr/bin/env bash
# One exact test per process preserves the case boundary in both the log and result table.
set -euo pipefail
group=${1:?trace group}
binary=${2:?unit test executable}
logs=${3:?log path}
mkdir -p "$logs"
git rev-parse HEAD > "$logs/head.txt"
printf 'case\tstarted\texit\n' > "$logs/results.tsv"
failed=0
ran=0
while IFS=$'\t' read -r shard name; do
  [[ $shard == "$group" ]] || continue
  short=${name##*::}
  log="$logs/$short.log"
  echo "::group::$short"
  export ADE_1108_CAUSES_CASE="$short"
  status=0
  "$binary" "$name" --exact --show-output --nocapture 2>&1 | tee "$log" || status=$?
  started=no
  if grep -qx 'running 1 test' "$log"; then
    started=yes
  fi
  printf '%s\t%s\t%d\n' "$name" "$started" "$status" | tee -a "$logs/results.tsv"
  if [[ $started != yes ]] || (( status != 0 )); then
    failed=1
  fi
  ran=$((ran + 1))
  echo "::endgroup::"
done < ../../.github/ade-1108-causes/cases.tsv
if (( ran == 0 )); then
  echo "::error::No cases for $group"
  exit 1
fi
exit "$failed"
