#!/usr/bin/env bash
# Probe for ADE-859, on its own branch only. One case, three ways: as it is, with the recovery's
# pass held over the case's last write, and held but with the writer's turn taken before the write.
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

mapfile -t cases < <("$bin" signed_out::an_agent_whose_other_account_resets_by_itself --list |
  tr -d '\r' | sed -n 's/: test$//p')
((${#cases[@]} == 1)) || { echo "expected 1 case, found ${#cases[@]}"; exit 1; }

table=()
unexpected=0
for hold in "" held mended; do
  want=green
  [[ $hold == held ]] && want=red
  W859_HOLD=$hold "$bin" "${cases[0]}" --exact --nocapture > run.log 2>&1
  status=$?
  if grep -aq "^test result: ok. 1 passed; 0 failed;" run.log && ((status == 0)); then
    got=green
  elif grep -aq "^test result: FAILED. 0 passed; 1 failed;" run.log; then
    got=red
  else
    got="no-result(exit $status)"
  fi
  echo "=== $PART hold=${hold:-none}: $got (wanted $want)"
  grep -a "W859 " run.log | sed 's/^.*W859 /W859 /'
  [[ $got == green ]] || grep -a -A3 "panicked at" run.log
  table+=("$PART | hold=${hold:-none} | $got | wanted $want")
  [[ $got == "$want" ]] || unexpected=1
done
echo "=== $PART table"
printf '%s\n' "${table[@]}"
exit "$unexpected"
