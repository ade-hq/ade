#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only: where seven Windows reds come from, and the whole
# account_plan on the head joined with group 75. It ends red when any run is red.
set -uo pipefail

bad=0

build() {
  cargo test --locked -p ade-core --features sandbox --lib --no-run \
    --message-format=json-render-diagnostics > build.json || exit 1
  bin=$(node -e 'const fs = require("fs");
    for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
      const { executable, profile } = JSON.parse(line);
      if (executable && profile?.test) console.log(executable.replaceAll("\\", "/"));
    }')
  [[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
}

run() {
  (cd crates/ade-core && "$bin" "$2" > ../../run.log 2>&1)
  local status=$?
  echo "=== $PART $1: exit $status"
  grep -a "^test result" run.log
  grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::account_plan::/  /' | sort
  ((status)) && sed -n '/^failures:/,$p' run.log |
    grep -aE -A4 "panicked at" | head -150
  ((status)) && bad=1
  return 0
}

rooms=account_plan::standing::stopped_work::own_stops::
passed=account_plan::room_wakes::an_agent_passed_over_says

git checkout -qf "$REF" || exit 1
echo "=== $PART: $(git log --oneline -1)"
bun run types > /dev/null || exit 1
bun run build > /dev/null || exit 1
build
if [[ $PART == join-* ]]; then
  run account-plan account_plan::
else
  run own-stops-1 "$rooms"
  run own-stops-2 "$rooms"
  for round in $(seq 1 20); do
    run "passed-$round" "$passed"
  done
fi

echo "=== $PART: bad=$bad"
exit $bad
