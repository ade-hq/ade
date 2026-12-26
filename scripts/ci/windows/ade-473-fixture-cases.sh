#!/usr/bin/env bash
set -euo pipefail

target=$1
cases=$2
expected=$3
cargo_target=(--lib)
if [[ "$target" != lib ]]; then
  cargo_target=(--test "$target")
fi

ran=0
finished=0
failed=0
did_nothing=0
while IFS= read -r case_name; do
  short_name=${case_name##*::}
  if cargo test --locked -p ade-core --features test-loopback,sandbox "${cargo_target[@]}" "$case_name" -- --exact --nocapture 2>&1 | tee ade-473-fixture-case.log; then
    if grep -F "ADE-473 finished assertions: $short_name" ade-473-fixture-case.log &&
      grep -F "1 passed; 0 failed;" ade-473-fixture-case.log; then
      ran=$((ran + 1))
      finished=$((finished + 1))
    else
      did_nothing=$((did_nothing + 1))
      echo "ADE-473 no assertion marker: $case_name"
    fi
  else
    if grep -Fq "running 1 test" ade-473-fixture-case.log; then
      ran=$((ran + 1))
    fi
    failed=$((failed + 1))
    echo "ADE-473 failed: $case_name"
  fi
done < "$cases"
echo "ADE-473 $cases ran=$ran did_nothing=$did_nothing finished=$finished failed=$failed"
test "$finished" -eq "$expected"
