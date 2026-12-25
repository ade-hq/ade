#!/usr/bin/env bash
# Probe (ADE-348), never merged. The case again and again in one process with its neighbours, as in
# the unit job, beside the whole core library in a second process: until three failures or 45 minutes.
set -uo pipefail
name=local_models::llama::tests::install_start_stop_restart_after_crash_and_rollback
library=(cargo test --locked -p ade-core --features sandbox --lib)
"${library[@]}" --no-run || exit 1
SECONDS=0
out=$RUNNER_TEMP/probe; mkdir -p "$out"; : > "$out/failed"
look() { # <where> <log>
  local others
  if grep -q "^test $name \.\.\. FAILED" "$2"; then
    echo "$1" >> "$out/failed"
    echo "PROBE348 FAILED in $1 at ${SECONDS}s"
    grep "PROBE348" "$2" | sort | uniq -c | sed 's/^/PROBE348 all: /' | cut -c1-600
    sed -n "/^---- $name stdout ----/,/^---- [^ ]* stdout ----\$/p" "$2" | head -60 | cut -c1-3000
  fi
  others=$(grep "^test .* \.\.\. FAILED" "$2" | grep -v "$name" | cut -d' ' -f2 | tr '\n' ' ')
  [ -z "$others" ] || echo "PROBE348 others in $1: $others"
  # A lost start can also hit a neighbour that hides it.
  grep "PROBE348 \(spawn\|bind\)" "$2" | sed "s/^/PROBE348 seen in $1: /" | cut -c1-600
}
(
  n=0
  while :; do
    n=$((n + 1))
    "${library[@]}" -- --skip ipc::control > "$out/library.log" 2>&1
    look "library $n" "$out/library.log"
  done
) &
beside=$!
round=0
while [ $SECONDS -lt 2700 ] && [ "$(wc -l < "$out/failed")" -lt 3 ]; do
  round=$((round + 1))
  "${library[@]}" -- lan:: local_models:: > "$out/case.log" 2>&1
  look "round $round" "$out/case.log"
  [ $((round % 50)) != 0 ] || echo "PROBE348 round $round at ${SECONDS}s, load $(cut -d' ' -f1 /proc/loadavg)"
done
kill "$beside"
echo "PROBE348 end: $round rounds, $(wc -l < "$out/failed") failures in ${SECONDS}s"
