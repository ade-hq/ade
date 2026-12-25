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
silent=a_wait_for_a_silent_codex_goes_on_when_another_account_gets_room
duty="$src/supervisor/duty.rs"
build
for round in 1 2 3; do
  run "head-$round" "$wakes"
done
run head-codex-rights account_plan::codex_rights::

perl -pi -e 's/\Q} else if reason != Some("busy") {\E/} else {/' "$duty"
grep -qF 'reason != Some("busy")' "$duty" && exit 1
build
run no-busy "$wakes$silent"
