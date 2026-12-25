#!/usr/bin/env bash
# Probe for the Windows red of one case of ADE-816, on its own branch only.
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

red=0
case=the_return_to_the_first_account_waits_for_a_command_that_costs_nothing
if [[ $PART == alone ]]; then
  runs=40 filter=("own_stops::command::$case")
else
  runs=10 filter=(standing::stopped_work::own_stops:: standing::stopped_work::orderly_stop::)
fi
for run in $(seq "$runs"); do
  "$bin" "${filter[@]}" --nocapture > run.log 2>&1
  status=$?
  echo "=== $PART run $run: exit $status"
  grep -a "^test result" run.log
  if ((status)); then
    # Every case by name.
    grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::stopped_work::/  /' | grep -a FAILED
    grep -a -A3 "panicked at" run.log | head -60
    grep -a "W816 [FHSTR] " run.log | cut -c1-1500 | tail -150
    red=1
  fi
done
exit "$red"
