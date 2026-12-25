#!/usr/bin/env bash
# The cases of ADE-835 on Windows, before and after the mend, on a probe branch only.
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

"$bin" own_stops::announced_reset:: own_stops::after_a_try:: --nocapture > run.log 2>&1
status=$?
echo "=== exit $status"
grep -a "^test result" run.log
grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::stopped_work::/  /'
grep -a -A3 "panicked at" run.log | head -120
exit "$status"
