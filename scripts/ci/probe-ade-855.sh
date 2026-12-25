#!/usr/bin/env bash
# Probe for the cases of ADE-855, on its own branch only.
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
for round in $(seq "$ROUNDS"); do
  "$bin" another_writer_lets_go_at_once a_stop_report_waits_no_longer \
    a_held_store_and_its_copies > run.log 2>&1
  status=$?
  echo "=== round $round: exit $status"
  grep -a "^test " run.log
  if ((status)); then
    grep -a -A6 "panicked at" run.log | head -60
    red=1
  fi
done
exit "$red"
