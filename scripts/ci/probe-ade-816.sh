#!/usr/bin/env bash
# Probe for ADE-816, on its own branch only: the red case and its neighbours, many times over in
# the build of the job "core library tasks, loopback", and the order built by hand.
set -uo pipefail

case=ipc::control::tests::account_plan::standing::stopped_work::own_stops
target=$case::an_agent_stopped_at_the_projects_share_is_told_once
window=$case::probe_816_a_gate_check_between_the_plan_and_the_reading

bin=$(cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run \
  --message-format=json-render-diagnostics |
  node -e 'let out = "";
    process.stdin.on("data", (d) => (out += d)).on("end", () => {
      for (const line of out.split("\n").filter(Boolean)) {
        const { executable, profile } = JSON.parse(line);
        if (executable && profile?.test) console.log(executable);
      }
    });')
[[ -x $bin ]] || { echo "no test binary: $bin"; exit 1; }
cd crates/ade-core

out=$(mktemp -d)
if [[ $PROBE_PART == 1 ]]; then
  echo "=== the order by hand"
  "$bin" "$window" --exact --nocapture > "$out/window.log" 2>&1
  echo "window case exit $?"
  grep -a "PROBE\|panicked\|test result" "$out/window.log"
  exit 0
fi

if [[ $PROBE_PART == 6 ]]; then
  echo "=== the cases of the mend, one at a time, with the order of the writes"
  failed=0
  for name in \
    a_move_whose_client_ends_at_its_start_leaves_the_share_as_the_reason \
    a_new_session_that_finds_no_account_leaves_the_share_as_the_reason \
    an_agent_whose_move_finds_no_account_comes_back_after_the_reset \
    an_agent_whose_moved_client_does_not_start_comes_back_after_the_reset \
    an_agent_whose_moved_client_ends_at_its_start_comes_back_after_the_reset; do
    for run in 1 2 3; do
      echo "=== $name run $run"
      "$bin" "$case::$name" --exact --nocapture > "$out/$name.log" 2>&1
      status=$?
      echo "exit $status"
      ((status)) && failed=1
      grep -a "PROBE\|panicked\|^  left\|^ right\|waiting for\|test result" "$out/$name.log" |
        grep -av "PROBE [0-9]* gate decision .*: clear"
    done
  done
  exit $failed
fi

echo "=== natural repeats"
end=$((SECONDS + ${PROBE_SECONDS:-600}))
loop() {
  local name=$1 runs=0 reds=0
  shift
  while ((SECONDS < end && reds < 3)); do
    runs=$((runs + 1))
    if ! "$bin" "$@" > "$out/$name.log" 2>&1; then
      reds=$((reds + 1))
      cp "$out/$name.log" "$out/red-$name-$runs.log"
    fi
  done
  echo "$name: $runs runs, $reds red"
}
for n in 1 2 3 4 5 6; do
  loop "case-$n" "$target" --exact &
done
for n in 1 2; do
  loop "neighbours-$n" standing::stopped_work:: --skip probe_816 --test-threads=4 &
done
wait

shopt -s nullglob
for red in "$out"/red-*.log; do
  echo "=== $(basename "$red")"
  grep -a "panicked\|^  left\|^ right\|waiting for\|test result" "$red" | head -20
  # The captured output of the failing test alone.
  awk '/^---- .* stdout ----/ { shown = 1 } /^failures:$/ { shown = 0 } shown' "$red" | head -400
done
reds=("$out"/red-*.log)
echo "red logs: ${#reds[@]}"
