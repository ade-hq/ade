#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only.
set -uo pipefail

base=0d84f89ad1ece93874e02bd365cca79aacded5ca
src=crates/ade-core/src
product=(pty/lifecycle/managed_plan.rs pty/lifecycle/managed_plan/route.rs
  pty/lifecycle/roles/recovery.rs supervisor/duty.rs)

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
  if [[ $2 == *room_wakes* || $2 == *a_press* ]]; then
    grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::account_plan::/  /' | sort
  fi
  ((status)) && sed -n '/^failures:/,$p' run.log |
    grep -aE "^---- |panicked at|assertion |left|right|waiting for |choice|generation|^    |^\[" |
    head -150
  return 0
}

if [[ $PART == linux ]]; then
  cargo clippy --locked -p ade-core --features sandbox --all-targets -- -D warnings > clippy.log 2>&1
  echo "=== linux clippy: exit $?"
  grep -aE -A12 "^(error|warning)" clippy.log | head -80
fi

wakes=account_plan::room_wakes::
reset=account_plan::room_wakes::earliest_reset::
press=account_plan::kept_client::a_press
duty="$src/supervisor/duty.rs"
build
for round in 1 2 3; do
  run "head-$round" "$wakes"
  run "head-press-$round" "$press"
done
run head-store store::database::
run head-account-plan account_plan::
run head-failed-try own_stops::announced_reset::

perl -pi -e 's/\Qadapter.answered_at.is_some() || launched\E/launched/' "$duty"
grep -qF 'adapter.answered_at.is_some()' "$duty" && exit 1
build
run no-answer "$reset"
git checkout -q HEAD -- "$duty"

perl -pi -e 's/\Qif adapter.met_limit {\E/if false {/' "$duty"
grep -qF 'if adapter.met_limit {' "$duty" && exit 1
build
run no-refusal "$reset"
git checkout -q HEAD -- "$duty"

# The product as it was: the schema step, the fields and the cases stay.
# No dated letter: the words of the failed try are said instead.
perl -pi -e 's/\Qif episode.names_reset(at).is_some() {\E/if false {/' "$duty"
grep -qF 'if episode.names_reset(at).is_some() {' "$duty" && exit 1
build
run no-letter "$reset"
git checkout -q HEAD -- "$duty"

# The dated letter is not remembered.
perl -pi -e 's/\Q || store.told_try_waits(role, generation)?\E//' "$duty"
grep -qF '|| store.told_try_waits' "$duty" && exit 1
build
run no-once "$reset"
git checkout -q HEAD -- "$duty"

# The task names no other account.
record="$src/tasks/record.rs"
perl -pi -e 's/\Q(!same).then(|| next.account_id.clone())\E/None/' "$record"
grep -qF '(!same).then' "$record" && exit 1
build
run no-account "$reset"
git checkout -q HEAD -- "$record"

# The task is read as the stop wrote it.
perl -pi -e 's/\Qreads_as_the_row(store, assignment)?;\E//' "$record"
grep -qF 'reads_as_the_row(store, assignment)?;' "$record" && exit 1
build
run no-read "$reset"
git checkout -q HEAD -- "$record"

# A record that says the agent ended is read as written.
perl -pi -e 's/^\s*\| Reason::Exited\r?\n//' "$record"
grep -qF '| Reason::Exited' "$record" && exit 1
build
run no-exited "$reset"
git checkout -q HEAD -- "$record"

# The task never says that adehq starts the agent.
perl -pi -e 's/\Qended.starts_again = Some(true);\E//' "$record"
grep -qF 'ended.starts_again = Some' "$record" && exit 1
build
run no-starts "$reset"
git checkout -q HEAD -- "$record"

# A failed try keeps the reset that its wait named.
perl -pi -e 's/^    episode\.next_reset = None;\n//' "$duty"
grep -q '^    episode\.next_reset = None;' "$duty" && exit 1
build
run no-clear "$reset"
git checkout -q HEAD -- "$duty"

git fetch -q --depth=1 origin "$base" || exit 1
for file in "${product[@]}"; do
  git show "$base:$src/$file" > "$src/$file" || exit 1
done
perl -pi -e 's/^(\s*)\Qdue_at: Some(at),\E\n/$1due_at: Some(at),\n$1next_reset: None,\n/' "$duty"
grep -qF 'next_reset: None,' "$duty" || exit 1
build
run base-reset "$reset"
run base-press "$press"
