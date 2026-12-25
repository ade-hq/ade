#!/usr/bin/env bash
# Probe for the cases of ADE-855, on its own branch only: the head, and the head with one line of
# the mend taken out. It passes only when exactly the expected cases are red.
set -uo pipefail

kept=a_stop_report_is_kept_when_another_writer_lets_go_at_once
bound=a_stop_report_waits_no_longer_than_the_bound_for_a_held_store
reading=a_limit_reading_is_kept_when_another_writer_lets_go_at_once
root=$PWD
unexpected=0

# variant <name> <rounds> <failed cases, sorted, each with a space after it>
variant() {
  local name=$1 rounds=$2 expected=$3 bin round status failed ran
  cargo test --locked -p ade-core --features sandbox --lib --no-run \
    --message-format=json-render-diagnostics > build.json || exit 1
  bin=$(node -e 'const fs = require("fs");
    for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
      const { executable, profile } = JSON.parse(line);
      if (executable && profile?.test) console.log(executable.replaceAll("\\", "/"));
    }')
  [[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
  for round in $(seq "$rounds"); do
    (cd crates/ade-core && "$bin" another_writer_lets_go_at_once a_stop_report_waits_no_longer \
      a_held_store_and_its_copies > "$root/run.log" 2>&1)
    status=$?
    failed=$(grep -a '\.\.\. FAILED' run.log | sed 's/ \.\.\. FAILED.*//; s/.*:://' | sort | tr '\n' ' ')
    ran=$(grep -a -c '^test .* \.\.\. ' run.log)
    echo "=== $name round $round: exit $status, ran $ran, failed: ${failed:-none}"
    if ((round == 1)) || [[ $failed != "$expected" ]]; then
      grep -a '^test ' run.log
      grep -a -A3 'panicked at' run.log | head -30
    fi
    [[ $failed == "$expected" && $ran == 4 ]] || unexpected=1
  done
  git checkout -q -- crates/ade-core/src
}

# take <file> <sed expression>: the line must be there.
take() {
  sed -i "$2" "$1"
  if git diff --quiet -- "$1"; then echo "nothing taken out of $1"; exit 1; fi
  git diff -- "$1"
}

variant head 20 ""
take crates/ade-core/src/store/accounts.rs \
  's/transaction_with_behavior(TransactionBehavior::Immediate)/transaction()/'
variant without-immediate 5 "$reading "
take crates/ade-core/src/store/database.rs '/connection\.busy_timeout(WRITE_LOCK_WAIT)?;/d'
variant without-timeout 5 "$kept $bound "
exit "$unexpected"
