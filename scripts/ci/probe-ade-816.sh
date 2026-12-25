#!/usr/bin/env bash
# Probe for ADE-816, on its own branch only: the cases of the card in the build of the job
# "core library tasks, loopback".
export ONLY=tried_no_more\|stays_full\|names_no_reset\|not_read_yet\|reset_account_is_held\|both_full\|before_the_room\|new_time\|another_client RUNS=1
set -uo pipefail

module=standing::stopped_work::own_stops::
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

export out bin
out=$(mktemp -d)
"$bin" "$module" --list 2>/dev/null | sed -n 's/: test$//p' | grep -E "$ONLY" > "$out/cases"
wc -l < "$out/cases"

one() {
  local name=$1 run log status
  for run in $(seq "$RUNS"); do
    log=$out/${name##*::}.$run.log
    "$bin" "$name" --exact --nocapture > "$log" 2>&1
    status=$?
    {
      echo "=== ${name##*::} run $run: exit $status"
      grep -a "^PROBE row" "$log"
      if ((status)); then
        grep -a -A4 "panicked" "$log" | head -40
      fi
    } > "$log.short"
  done
}
export -f one
xargs -P 3 -I{} bash -c 'one {}' < "$out/cases"
cat "$out"/*.short
! grep -q "exit [1-9]" "$out"/*.short
