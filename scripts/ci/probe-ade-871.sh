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
record=$src/store/recovery.rs
duty=$src/supervisor/duty.rs
look=$src/pty/lifecycle/roles/recovery.rs

# Clippy alone, in a job of its own that answers first.
if [[ $PART == check ]]; then
  cargo clippy --locked -p ade-core --features sandbox --all-targets -- -D warnings
  exit
fi

build
for round in 1 2 3; do
  run "head-$round" "$reset"
done
for round in $(seq 1 10); do
  run "head-row-$round" "${reset}a_row_names_no_reset"
done
run head-account-plan account_plan::
run head-tasks tasks::
run head-database store::database::

# A queued wait keeps the other account's reset for the row.
perl -0pi -e 's/episode\.next_reset = None;(\s*\}\s*episode\.wait_reason)/$1/' "$duty"
git diff --quiet "$duty" && exit 1
build
run no-queued "${reset}a_reset_that_time_proves"
git checkout -q HEAD -- "$duty"

# The agent's own account comes last among equal ends.
perl -pi -e 's/frees\.insert\(0, own\);/frees.push(own);/' "$look"
git diff --quiet "$look" && exit 1
build
run no-tie "${reset}of_two_resets"
git checkout -q HEAD -- "$look"

# The row reads what is stored, past the one rule.
perl -pi -e 's/episode\.names_reset\(at\)\.cloned\(\)\)/episode.next_reset.clone())/' "$record"
git diff --quiet "$record" && exit 1
build
run no-row-rule "${reset}a_row_names_no_reset"
git checkout -q HEAD -- "$record"

echo "=== $PART: bad=$bad"
exit $bad
