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
for run in $(seq 4); do
  "$bin" standing::stopped_work::own_stops:: --nocapture > run.log 2>&1
  status=$?
  echo "=== beside run $run: exit $status"
  grep -a "^test result" run.log
  # By name, the eight that were red.
  grep -a "^test .*own_stops.*\.\.\. " run.log |
    grep -a "both_full\|names_no_reset\|not_read_yet\|proven_try_is_read\|before_the_room\|proven_reset_fails\|stays_full\|keeps_failing" |
    sed 's/^test .*own_stops::/  /'
  grep -a "\.\.\. FAILED" run.log
  if ((status)); then
    grep -a "W816 LATE\|W816 NEVER\|panicked at" run.log | head -30
    grep -a -A3 "panicked at" run.log | head -60
    grep -a "W816 \[" run.log | head -500
    grep -a "W816 reading deleted\|W816 sign_in" run.log | head -300
    grep -a "W816 question\|W816 ask .*exit 1" run.log | head -100
    red=1
  fi
done
exit "$red"
