#!/usr/bin/env bash
# Probe for ADE-859, on its own branch only. The person gives the role back to the plan: as the case
# has it, with a pass of the recovery at work, and the same with the earlier time kept.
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

name=ipc::control::tests::account_plan::kept_client::an_agent_at_its_limit_goes_on_at_once_when_the_plan_has_its_client_again
[[ $("$bin" "$name" --exact --list | grep -ac ": test") == 1 ]] || { echo "case not found"; exit 1; }

table=()
unexpected=0
run_variant() { # name, wanted, then the environment of the variant
  local variant=$1 want=$2
  shift 2
  env "$@" "$bin" "$name" --exact --nocapture > run.log 2>&1
  local status=$? got
  if grep -aq "^test result: ok. 1 passed; 0 failed;" run.log && ((status == 0)); then
    got=green
  elif grep -aq "^test result: FAILED. 0 passed; 1 failed;" run.log; then
    got=red
  else
    got="no-result(exit $status)"
  fi
  echo "=== $PART $variant: $got (wanted $want)"
  grep -a "W859 " run.log | sed 's/^.*W859 /W859 /'
  [[ $got == green ]] || grep -a -A3 "panicked at" run.log | cut -c1-600
  table+=("$PART | $variant | $got | wanted $want")
  [[ $got == "$want" ]] || unexpected=1
}

run_variant as-it-is green W859_NONE=1
run_variant held red W859_PRESS=1
run_variant held-keep green W859_PRESS=1 W859_KEEP=1
echo "=== $PART table"
printf '%s\n' "${table[@]}"
exit "$unexpected"
