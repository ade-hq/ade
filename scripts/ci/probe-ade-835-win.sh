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

# One thread and nothing captured: the case that ends the process is the last one that began, and
# every panic is in the log when it happens.
"$bin" account_plan::standing::stopped_work:: --test-threads=1 --nocapture > one.log 2>&1
echo "=== stopped_work exit $?"
grep -a "^test result" one.log
echo "=== cases, one thread"
grep -aoE "^test ipc[^ ]+ \.\.\.|^(ok|FAILED)$|\.\.\. (ok|FAILED)$" one.log | tr '\n' ' ' | sed 's/test ipc::control::tests::account_plan::standing::stopped_work::/\n  /g'
echo
echo "=== panics, one thread"
grep -a -A6 "panicked at\|overflowed its stack\|fatal runtime error\|memory allocation\|STATUS_" one.log | cut -c1-400 | head -700
echo "=== the end of that run"
tail -30 one.log | cut -c1-400
