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
build
for round in 1 2 3 4 5; do
  run "head-$round" "$wakes"
done

perl -pi -e 's/if duty\.is_some\(\) \|\| current\.due_at == episode\.due_at \{/if true {/' \
  "$src/supervisor/duty.rs"
grep -q "if true {" "$src/supervisor/duty.rs" || exit 1
build
run no-give-up-guard a_plan_saved_while_the_recovery_gives_up_is_heard

for file in "${product[@]}"; do
  git show "$base:$src/$file" > "$src/$file" || exit 1
done
build
run base-product "$wakes"
