#!/usr/bin/env bash
# Probe for ADE-865, on its own branch only.
set -uo pipefail

base=cf158f84a5b093bb715d455760b497a03c546430
src=crates/ade-core/src
product=(accounts/mod.rs accounts/plan_editor.rs ipc/dispatch/pick_calls.rs pty/lifecycle.rs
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
  if [[ $2 == *room_wakes* || $2 == a_plan* ]]; then
    grep -a "^test ipc.*\.\.\. " run.log | sed 's/^test .*::account_plan::/  /' | sort
  fi
  ((status)) && sed -n '/^failures:/,$p' run.log |
    grep -aE "^---- |panicked at|assertion |left|right|waiting for |choice|generation|^    |^\[" |
    head -150
  return 0
}

wakes=account_plan::room_wakes::
terminal=a_wait_for_an_open_conversation_goes_on_when_its_terminal_ends
duty="$src/supervisor/duty.rs"
build
for round in 1 2 3; do
  run "head-$round" "$wakes"
done

without() {
  git checkout -q -- "$duty"
  perl -pi -e "s/\Q$1\E/$2/" "$duty"
  grep -qF "$2" "$duty" || exit 1
  build
  run "$3" "$wakes$terminal"
}

without 'let own = closed.contains(&Some(episode.project_id.clone()));' 'let own = true;' \
  no-project-scope
without 'let anywhere = closed.contains(&None);' 'let anywhere = false;' no-unowned-terminal
