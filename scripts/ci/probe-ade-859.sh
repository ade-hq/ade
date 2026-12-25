#!/usr/bin/env bash
# Probe for ADE-859, on its own branch only.
set -uo pipefail

cargo test --locked -p ade-core --features sandbox --lib --no-run \
  --message-format=json-render-diagnostics > build.json || exit 1
bin=$(node -e 'const fs = require("fs");
  for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
    const { executable, profile } = JSON.parse(line);
    if (executable && profile?.test) console.log(executable.replaceAll("\\", "/"));
  }')
[[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
cd crates/ade-core

case_name=ipc::control::tests::account_plan::standing::stopped_work::own_stops::an_agent_that_waits_past_its_reset_has_the_new_time_in_its_record
if [[ $PART == linux ]]; then
  rounds=40
  expected=1
  filters=(--exact "$case_name")
else
  rounds=4
  filters=(standing::stopped_work::own_stops:: standing::stopped_work::orderly_stop::)
  expected=$("$bin" "${filters[@]}" --list | grep -ac ": test$")
  ((expected > 1)) || exit 1
fi

echo "=== $PART expecting $expected cases per round"
red=0
for run in $(seq "$rounds"); do
  "$bin" "${filters[@]}" --nocapture > run.log 2>&1
  status=$?
  echo "=== $PART round $run: exit $status"
  grep -a "^test result" run.log
  grep -aE "W859 (START|STOP|GAP) |ADE859 " run.log
  grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::stopped_work::/  /'
  if ! grep -aEq "^test result: ok. $expected passed; 0 failed; 0 ignored;" run.log; then
    red=1
  fi
  if ((status)); then
    grep -aE "panicked at|waiting for the new time|the core did not stop by itself|the core was not ready" run.log
    red=1
  fi
done
exit "$red"
