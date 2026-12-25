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

# Native exit code through node; Git Bash reports 127 for several causes.
node -e 'const { spawnSync } = require("child_process");
  const log = require("fs").openSync("run.log", "w");
  const { status, signal } = spawnSync(process.argv[1], ["--nocapture"], { stdio: ["ignore", log, log] });
  console.log("=== native exit", status, status === null ? signal : "0x" + (status >>> 0).toString(16));
' "$bin"
grep -a "^test result" run.log
echo "=== red"
grep -a "FAILED$" run.log | head -60
echo "=== what ends a process"
grep -a -B3 -A8 "while panicking\|panic in a destructor\|panicked while processing\|overflowed its stack\|fatal runtime error\|memory allocation of\|STATUS_\|cannot unwind\|abort" run.log | cut -c1-300 | head -150
echo "=== poisoned"
grep -a -B2 -A3 "poisoned\|PoisonError" run.log | cut -c1-300 | head -80
echo "=== last 60 lines"
tail -60 run.log | cut -c1-300
