#!/usr/bin/env bash
# Probe for ADE-857, on its own branch only.
set -uo pipefail

moves=crates/ade-core/src/pty/lifecycle/moves.rs
module=account_plan::standing::limit_move::

build() {
  cargo test --locked -p ade-core --features sandbox --lib --no-run \
    --message-format=json-render-diagnostics > build.json || exit 1
  bin=$(node -e 'const fs = require("fs");
    for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
      const { executable, profile } = JSON.parse(line);
      if (executable && profile?.test) console.log(executable);
    }')
  [[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
}

run() {
  local name=$1
  shift
  (cd crates/ade-core && "$bin" "$@" > ../../run.log 2>&1)
  local status=$?
  echo "=== $PART $name: exit $status"
  grep -a "^test " run.log | sed 's/^test .*::limit_move::/  /'
  ((status)) && sed -n '/^failures:/,$p' run.log | grep -aE "^---- |panicked at|^[a-z].*" | head -60
  return 0
}

forced() {
  for round in 1 2 3; do
    run "$1-forced-$round" right_after_the_choice right_after_the_second_choice
  done
}

build
forced head
for round in 1 2 3; do run "head-module-$round" "$module"; done

cp "$moves" moves.kept
perl -pi -e 's/store\(silent \|\| answered, /store(silent, /' "$moves"
cmp -s "$moves" moves.kept && exit 1
build
forced no-bound

cp "$moves" moves.one
perl -pi -e 's/if answered && !chose_again \{/if false \&\& answered \&\& !chose_again {/' "$moves"
cmp -s "$moves" moves.one && exit 1
build
forced no-mend
for round in 1 2 3; do run "no-mend-module-$round" "$module"; done
