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
    if ((status)); then
      grep -a "^W816\|panicked at" run.log | grep -a -v "(after the write)" | head -300
      red=1
    else
      grep -a "^W816 round" run.log
    fi
  done
else
  for run in $(seq 4); do
    "$bin" standing::stopped_work::own_stops:: --nocapture > run.log 2>&1
    status=$?
    echo "=== beside run $run: exit $status"
    grep -a "^test result\|\.\.\. FAILED\|W816 round" run.log | head -40
    if ((status)); then
      grep -a "W816 LATE\|W816 NEVER\|panicked at" run.log | head -30
      grep -a "W816 \[\|W816 sign_in\|W816 reading deleted\|W816 question\|W816 ask .*exit 1" run.log | head -900
      red=1
    fi
  done
fi
exit "$red"
