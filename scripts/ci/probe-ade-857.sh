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
    run "$1-forced-$round" right_after_the_choice right_after_the_second_choice no_late_answer
  done
}

if [[ $PRODUCT == before ]]; then
  git checkout a85774a9d9fb8b48c924ee6dbbdc38070a471f10 -- "$moves" \
    crates/ade-core/src/pty/lifecycle/managed_plan/history.rs || exit 1
fi
git diff --cached --stat
build

# Each case in a process of its own, with its words printed at once: a case that fails while the
# core is held at a gate may never end by itself.
limit=90
cases=(an_answer_that_comes_right_after_the_choice_takes_the_agent_at_once
  another_answer_right_after_the_second_choice_leaves_the_account_to_the_next_try
  an_answer_right_after_the_choice_counts_beside_a_client_that_is_still_silent
  numbers_without_the_window_of_a_share_are_no_late_answer)
cd crates/ade-core || exit 1
for round in 1 2 3; do
  pids=()
  for case in "${cases[@]}"; do
    perl -e 'alarm shift; exec @ARGV' "$limit" "$bin" "$case" --nocapture > "$case.log" 2>&1 &
    pids+=($!)
  done
  for index in "${!cases[@]}"; do
    wait "${pids[$index]}"
    status=$?
    note=
    ((status == 142)) && note=" (ended by the limit of $limit s)"
    echo "=== $PART $PRODUCT round $round ${cases[$index]}: exit $status$note"
    grep -aE -A3 "^test |panicked at|^test result" "${cases[$index]}.log" | cut -c1-400 | head -30
  done
done
cd ../..
if [[ $PRODUCT == head ]]; then
  for round in 1 2; do run "$PRODUCT-module-$round" "$module"; done
fi
