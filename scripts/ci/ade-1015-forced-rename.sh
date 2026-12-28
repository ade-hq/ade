#!/usr/bin/env bash
set -euo pipefail

task_test=tasks::tests::review_verifies_failed_ci_on_a_covered_rebase_and_keeps_closed_acceptance
source_file=crates/ade-core/src/tasks/tests.rs

case "${1:?mode required}" in
  without-wait)
    node --input-type=module <<'NODE'
import { readFileSync, writeFileSync } from 'node:fs';
const path = "crates/ade-core/src/tasks/tests.rs";
const source = readFileSync(path, "utf8");
const before = '        if let Some(read) = closing_read {\n            read.wait();\n        }';
if (source.split(before).length !== 2) throw Error("the fixture wait must occur once");
writeFileSync(path, source.replace(before, before.replace("read.wait();", "drop(read);")));
NODE
    ;;
  with-wait) ;;
  *) exit 2 ;;
esac

if [[ "${2:?action required}" == compile ]]; then
  exec cargo clippy --locked -p ade-core --features sandbox --lib --tests -- -D warnings
fi

round_log="$RUNNER_TEMP/ade-1015-$1"
mkdir -p "$round_log"
rename_line="$(awk 'index($0, "std::fs::rename(&path, root.join(\"removed-shop\")).unwrap();") {print NR}' "$source_file")"
[[ "$rename_line" =~ ^[0-9]+$ ]]
for round in {1..10}; do
  echo "ADE-1015 $1 round $round"
  log="$round_log/$round.log"
  result=0
  cargo test --locked -p ade-core --features sandbox --lib "$task_test" -- --exact --nocapture 2>&1 | tee "$log" || result=$?
  head="$(sed -nE 's/^ADE-1015 FORCE entered head=([[:xdigit:]]+) pid=[0-9]+\r?$/\1/p' "$log")"
  [[ "$head" =~ ^[0-9a-f]{40}$ ]]
  grep -F 'ADE-1015 FORCE closing_read=some' "$log"
  grep -F "ADE-1015 FORCE child exited head=$head" "$log"
  if [[ "$1" == with-wait ]]; then
    [[ "$result" == 0 ]]
    grep -F "ADE-1015 FORCE waiting head=$head" "$log"
    grep -F "test $task_test ... ok" "$log"
  else
    [[ "$result" == 101 ]]
    [[ "$(grep -c 'panicked at ' "$log")" == 1 ]]
    sed 's#\\#/#g' "$log" | grep -F "panicked at $source_file:$rename_line:"
    grep -F 'Os { code: 32,' "$log"
    grep -F "test $task_test ... FAILED" "$log"
    if grep -Fq 'ADE-1015 FORCE waiting' "$log"; then
      echo 'The control unexpectedly called ClosingRead::wait.'
      exit 2
    fi
  fi
done
if [[ "$1" == without-wait ]]; then
  echo 'All 10 controls failed at the unchanged rename with Windows error 32.'
  exit 1
fi
