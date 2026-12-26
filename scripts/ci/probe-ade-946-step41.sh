#!/usr/bin/env bash
# Probe for schema step 41 of ADE-946, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -300; failed=1; fi
}
files=(handover_flow project_create store_control store_creations store_database store_handovers store_tasks)
case $PART in
store)
  run --no-fail-fast --lib -- store:: role_titles::
  names=(); for f in crates/ade-core/tests/store_*.rs; do names+=(--test "$(basename "$f" .rs)"); done
  run --no-fail-fast "${names[@]}" --test handover_flow --test project_create ;;
listed) names=(); for f in "${files[@]}"; do names+=(--test "$f"); done; run --no-fail-fast "${names[@]}" ;;
rest_files)
  names=(); for f in crates/ade-core/tests/*.rs; do n=$(basename "$f" .rs); [[ " ${files[*]} " == *" $n "* ]] || names+=(--test "$n"); done
  run --no-fail-fast "${names[@]}" ;;
plan) run --no-fail-fast --lib -- account_plan:: ;;
rest) run --no-fail-fast --lib -- --skip account_plan:: --skip store:: --skip role_titles:: ;;
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
clippy) cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
unit) bun run test:ui || failed=1 ;;
red)
  db=crates/ade-core/src/store/database.rs
  echo "=== RED 1: the update leaves step 41 out"
  sed -i 's/^        40 => install_v41(&transaction)?,$/        40 => {}/' $db; git diff --stat; run --lib -- an_older_project_does_not_work_on_all
  git checkout -q HEAD -- crates
  echo "=== RED 2: step 41 puts every project on all accounts"
  sed -i 's/DEFAULT 0/DEFAULT 1/' crates/ade-core/src/store/schema-v41.sql; git diff --stat; run --lib -- an_older_project_does_not_work_on_all
  git checkout -q HEAD -- crates
  failed=0 ;;
esac
exit "$failed"
