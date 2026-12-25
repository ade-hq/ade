#!/usr/bin/env bash
# Probe for ADE-864, on its own branch only. The new case five times without the mend (W864_OFF) and
# five times with it, then the cases beside it once with it.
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

module=ipc::control::tests::account_plan::kept_client::
name=${module}a_press_while_the_recovery_looks_is_not_written_over
[[ $("$bin" "$name" --exact --list | grep -ac ": test") == 1 ]] || { echo "case not found"; exit 1; }

table=()
unexpected=0
run_variant() { # label, wanted, then the environment
  local variant=$1 want=$2
  shift 2
  env "$@" "$bin" "$name" --exact > run.log 2>&1
  local status=$? got
  if grep -aq "^test result: ok. 1 passed; 0 failed;" run.log && ((status == 0)); then
    got=green
  elif grep -aq "^test result: FAILED. 0 passed; 1 failed;" run.log; then
    got=red
  else
    got="no-result(exit $status)"
  fi
  echo "=== $PART $variant: $got (wanted $want)"
  [[ $got == green ]] || grep -a -A3 "panicked at" run.log | cut -c1-600
  table+=("$PART | $variant | $got | wanted $want")
  [[ $got == "$want" ]] || unexpected=1
}

for round in 1 2 3 4 5; do
  run_variant "without the mend, round $round" red W864_OFF=1
  run_variant "with the mend, round $round" green W864_NONE=1
done

"$bin" "$module" > module.log 2>&1 || unexpected=1
echo "=== $PART the module with the mend"
grep -a "^test result:\|\.\.\. FAILED\|panicked at" module.log | cut -c1-400

echo "=== $PART table"
printf '%s\n' "${table[@]}"
exit "$unexpected"
