#!/usr/bin/env bash
# Probe for ADE-829, on its own branch only: the cases of the card in the build of the job
# "core library tasks, loopback".
export ONLY='orderly_stop::an_agent_whose_way_back|overloaded::a_return_waits_for_the_model|command::the_return_to_the_first_account' RUNS=2
set -uo pipefail

module=account_plan::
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
