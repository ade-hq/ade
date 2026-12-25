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

case=an_agent_whose_left_account_stays_full_is_tried_again_where_the_move_put_it
name=$("$bin" "$case" --list 2>/dev/null | tr -d '\r' | sed -n 's/: test$//p')
[[ $name == *"::$case" ]] || { echo "no case: $name"; exit 1; }
red=0
if [[ $PART == alone-* ]]; then
  for run in $(seq 25); do
    "$bin" "$name" --exact --nocapture > run.log 2>&1
    status=$?
    echo "=== alone run $run: exit $status"
    grep -a "^W816\|panicked at\|^the selected\|^later than" run.log | head -120
    ((status)) && red=1
  done
else
  for run in $(seq 4); do
    "$bin" standing::stopped_work::own_stops:: --nocapture > run.log 2>&1
    status=$?
    echo "=== beside run $run: exit $status"
    grep -a "^W816\|panicked at\|^the selected\|^later than\|^test result" run.log | head -160
    grep -a "$case \.\.\.\|\.\.\. FAILED" run.log | head -20
    ((status)) && red=1
  done
fi
exit "$red"
