#!/usr/bin/env bash
# ADE-562, see .github/workflows/ready-probe.yml. Repeats the cases until three cores were not
# ready or 13.5 minutes after the job began, then says how many cores were ready, how long that took, and tells every one that was not.
set -euo pipefail
out=$RUNNER_TEMP/probe
mkdir -p "$out"
export PROBE_READY_FILE=$out/ready.txt
: > "$PROBE_READY_FILE"
cd crates/ade-core

restarts='managed_codex_recovery_resumes|reboot|restart|explicit_stop|interrupted_move|without_room|recovery_waits_for_a_held|recovery_whose_successor|carries_the_saved_full|permission_it_was_launched|asks_for_the_saved_language|when_the_core_stopped|assigned_duty|overlapping_duty|deliberate_close'
"$TESTS" --list --format terse ipc::control::tests | sed -n 's/: test$//p' > "$out/cases"
[[ $CASES == all ]] || { grep -E "$restarts" "$out/cases" > "$out/some"; mv "$out/some" "$out/cases"; }
mapfile -t cases < "$out/cases"
echo "${#cases[@]} cases"
((${#cases[@]} > 10))

until=$((STARTED + 810))
# Three such cores answer the question, so a shard that has them stops.
red() { cat "$out"/*-*.log 2> /dev/null | grep -c "the core was not ready in" || true; }
one() {
  local pass=0 left
  while left=$((until - $(date +%s))) && ((left > 5)) && (($(red) < 3)); do
    pass=$((pass + 1))
    timeout --kill-after=2 "$left" "$TESTS" --exact --test-threads="$THREADS" "${cases[@]}" \
      > "$out/$1-$pass.log" 2>&1 || true
  done
}
for ((n = 1; n <= PROCESSES; n++)); do one "$n" & done
wait

cd "$out"
echo "$(ls ./*-*.log | wc -l) passes, $(wc -l < ready.txt) cores ready"
sort -n ready.txt | awk '{ t[NR] = $1 } END { if (NR) printf "ready after ms: median %d, 99%% %d, 99.9%% %d, last %d\n", t[int((NR + 1) / 2)], t[int(NR * 0.99) + (NR < 100)], t[int(NR * 0.999) + (NR < 1000)], t[NR] }'
echo "Cases that failed, with their count:"
grep -hE '^test .* FAILED$' ./*-*.log | sort | uniq -c | sort -rn || true
echo "Why, without the cores that were not ready:"
grep -hA1 "panicked at" ./*-*.log | grep -v "panicked at\|^--\|was not ready" | cut -c1-200 | sort | uniq -c | sort -rn | head -20 || true
red=$(red)
echo "Cores that were not ready: $red"
sed -sn '/the core was not ready in/,/^end of the start/p' ./*-*.log | head -600
((red == 0)) || { echo "::error title=Not ready::$red cores were not ready in 10 seconds"; exit 1; }
