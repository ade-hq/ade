#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only. It ends red when a run of the head is red, and when a
# broken head stays green.
set -uo pipefail

src=crates/ade-core/src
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
    grep -aE "^---- |panicked at|assertion |left|right|waiting for |choice|generation|^    |^\[" |
    head -150
  if [[ $1 == head-* ]]; then
    ((status)) && bad=1
  else
    ((status)) || bad=1
  fi
  return 0
}

reset=account_plan::room_wakes::earliest_reset::
record="$src/tasks/record.rs"
case_name=a_task_says_that_the_agent_starts_again
# Clippy alone, in a job of its own that answers first.
if [[ $PART == check ]]; then
  cargo clippy --locked -p ade-core --features sandbox --all-targets -- -D warnings
  exit
fi

build
for round in 1 2 3; do
  run "head-$round" "$reset"
done
# The two cases that timed out now and then before their limit reached the tab.
for round in $(seq 1 15); do
  run "head-limit-$round" "${reset}a_task_reads_the_rows_reset"
done

# Every case that stops an agent or reads a task, since the served read changed.
run head-account-plan account_plan::
run head-tasks tasks::
run head-store store::tests::

# The task never says that adehq starts the agent.
perl -pi -e 's/\Qended.starts_again = Some(true);\E//' "$record"
grep -qF 'ended.starts_again = Some' "$record" && exit 1
build
run no-starts "$case_name"
git checkout -q HEAD -- "$record"

# A record that says the agent ended is read as written.
perl -pi -e 's/^\s*\| Reason::Exited\r?\n//' "$record"
grep -qF '| Reason::Exited' "$record" && exit 1
build
run no-exited "$reset"
git checkout -q HEAD -- "$record"

echo "=== $PART: bad=$bad"
exit $bad
