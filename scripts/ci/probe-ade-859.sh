#!/usr/bin/env bash
# Probe for ADE-859, on its own branch only. One binary, the module own_stops three ways: as it is,
# with every pass slow before it writes a wait, and slow with the second mend's turn taken.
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

filter=standing::stopped_work::own_stops::
expected=$("$bin" "$filter" --list | grep -ac ": test")
((expected > 1)) || exit 1

run_variant() { # name, then the environment of the variant
  local name=$1
  shift
  env "$@" "$bin" "$filter" > "$name.log" 2>&1
  echo "=== $PART $name: exit $?, $expected cases"
  grep -a "^test result" "$name.log"
  grep -a "^test ipc.*FAILED" "$name.log" | sed "s/^test .*::stopped_work::/RED $PART $name /"
  grep -a -A3 "panicked at" "$name.log" | sed "s/^/  $name: /" | cut -c1-600
}

run_variant plain W859_NONE=1
run_variant slow W859_SLOW_MS=800
run_variant slow-turn W859_SLOW_MS=800 W859_TURN=1
# The list is the result. The run is green only when nothing is red as it is or with the turn.
for name in plain slow-turn; do
  grep -aq "^test result: ok. $expected passed; 0 failed; 0 ignored;" "$name.log" || exit 1
done
