#!/usr/bin/env bash
# Probe (ADE-348), never merged. The tests of lan and local_models again and again in one process, as
# in the unit job, beside the whole core library in a second one: until three rounds with a red case
# of local_models, or 45 minutes. A red round is printed whole.
set -uo pipefail
bin=$(cargo test --locked -p ade-core --features sandbox --lib --no-run --message-format=json |
  jq -r 'select(.executable != null and (.target.name | test("^ade[-_]core$")) and (.target.kind | index("lib")) and .profile.test) | .executable' | tail -1)
[ -x "$bin" ] || { echo "PROBE348 no test program: $bin"; exit 1; }
cd crates/ade-core || exit 1
# By full name: the filter `lan::` alone takes `account_plan::` along, five minutes a round.
mapfile -t cases < <("$bin" --list --format terse | sed -n 's/: test$//p' | grep '^lan::\|^local_models::')
[[ ${#cases[@]} -gt 50 && ${#cases[@]} -lt 200 ]] || { echo "PROBE348 wrong cases: ${#cases[@]}"; exit 1; }
SECONDS=0
out=$RUNNER_TEMP/probe; mkdir -p "$out"; : > "$out/failed"
stamp() { perl -MTime::HiRes=time -ne 'BEGIN { $| = 1 } printf "%.3f %s", time, $_'; }
look() { # <where> <log with times>
  local red
  red=$(grep -aoE " test [a-z_:0-9A-Z]+ \.\.\. FAILED" "$2" | cut -d' ' -f3 | tr '\n' ' ')
  [ -n "$red" ] || return 0
  echo "PROBE348 RED in $1 at ${SECONDS}s: $red"
  [[ $red == *local_models::* ]] || return 0
  echo "$1" >> "$out/failed"
  echo "PROBE348 BEGIN $1"
  # Every case with the time it ended, then the whole output of the red ones.
  if [[ $1 == round* ]]; then cat "$2"; else grep -a " local_models::\| lan::" "$2"; sed -n '/^[0-9.]* failures:$/,$p' "$2"; fi | cut -c1-3000 | head -1500
  if [[ $1 == round* ]]; then echo "PROBE348 the library's last lines at that time"; tail -40 "$out/library.log" | cut -c1-200; fi
  echo "PROBE348 END $1"
}
(
  n=0
  while :; do
    n=$((n + 1))
    "$bin" --skip ipc::control 2>&1 | stamp > "$out/library.log"
    look "library $n" "$out/library.log"
  done
) &
beside=$!
trap 'kill "$beside" 2>/dev/null' EXIT
round=0
while [ $SECONDS -lt 2700 ] && [ "$(wc -l < "$out/failed")" -lt 3 ]; do
  round=$((round + 1))
  echo "0 round $round begins $(date +%s.%3N)" > "$out/case.log"
  "$bin" --exact "${cases[@]}" 2>&1 | stamp >> "$out/case.log"
  look "round $round" "$out/case.log"
  if [ $round = 3 ]; then
    echo "PROBE348 a round: $(grep -a "test result" "$out/case.log" | cut -c1-140); beside it $(pgrep -fc "$bin --skip") library"
    [ $SECONDS -lt 90 ] || { echo "PROBE348 too slow, 3 rounds in ${SECONDS}s"; exit 1; }
  fi
  [ $((round % 50)) != 0 ] || echo "PROBE348 round $round at ${SECONDS}s, load $(cut -d' ' -f1 /proc/loadavg)"
done
echo "PROBE348 end: $round rounds, $(wc -l < "$out/failed") red in ${SECONDS}s"
