#!/usr/bin/env bash
# Probe for ADE-864 on the 829 head, on its own branch only. One binary, the module own_stops four
# ways: as it is, and with every pass slow before it writes a wait: without the mend, with it, and
# with it where the cases write the time now instead of 0 for "look now".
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
run_variant slow-off W859_SLOW_MS=800 W864_OFF=1
run_variant slow W859_SLOW_MS=800
run_variant slow-now W859_SLOW_MS=800 W864_NOW=1
# The list is the result. The run is green only when nothing is red as it is.
grep -aq "^test result: ok. $expected passed; 0 failed; 0 ignored;" plain.log || exit 1
