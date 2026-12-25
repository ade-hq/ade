#!/usr/bin/env bash
# ADE-835 on Windows, on a probe branch only.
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

# All the library cases: every case that turns red on Windows is wanted by name, old ones too.
"$bin" > run.log 2>&1
status=$?
echo "=== exit $status"
grep -a "^test result" run.log
echo "=== red"
grep -a "^test .*\\.\\.\\. FAILED" run.log
echo "=== cases of ADE-835 and after_a_try"
grep -aE "^test .*(announced_reset|after_a_try)::.*\\.\\.\\. " run.log | sed "s/^test .*::stopped_work::/  /"
echo "=== where"
grep -a -A4 "panicked at" run.log | head -600
exit "$status"
