#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only: the row with fresh numbers, on the join and on main's product.
set -uo pipefail
CASE=a_restart_of_the_computer_starts_nobody_where_a_key_pays
FILE=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in.rs
MAIN=7d3466f6343ac44b7504b7973346231c6ac5bb36
PART_ONE=9effe42ed7c1322e11d530828f7acaa6e5a195ba
bad=0
run() {
  cargo test --locked -p ade-core --features sandbox --lib --no-fail-fast -- "$@" > run.log 2>&1
  echo "exit $?"
  echo "--- run.log whole"; cat run.log; echo "--- run.log ends"
  # Cargo writes "error: test failed" for a red test too, so only these two mean a failed build.
  if grep -aqE '^error(\[|: could not compile)|could not compile' run.log; then echo "BUILD FAILED"; exit 1; fi
}
places() { grep -aE -A1 "^thread '.*' (\([0-9]+\) )?panicked at " run.log | sed 's/^/PLACE /'; }
case $PART in
join)
  for round in 1 2 3 4 5; do
    echo "=== the join, round $round"
    run "$CASE"
    if grep -aqE "^test result: ok\. 1 passed" run.log; then echo "JOIN green $CASE, round $round"
    else echo "JOIN RED $CASE, round $round"; places; bad=1; fi
  done
  echo "=== every case of the file on the join"
  run paid_sign_in::
  places; grep -a "^test result" run.log | sed 's/^/JOIN file: /'
  grep -aqE "^test result: ok\." run.log || bad=1
  ;;
main)
  cp "$FILE" "$RUNNER_TEMP/case.rs"
  git fetch -q --depth 1 origin $PART_ONE && git fetch -q --depth 1 origin $MAIN || exit 1
  # The cases of part one and the new row, on the product of main.
  git read-tree -u --reset $PART_ONE || exit 1
  git diff --name-only $MAIN $PART_ONE -- crates/ade-core/src | grep -vE '/tests/|/tests\.rs' > product.txt
  while read -r file; do
    if git cat-file -e "$MAIN:$file" 2>/dev/null; then git checkout -q $MAIN -- "$file" || exit 1; fi
  done < product.txt
  cp "$RUNNER_TEMP/case.rs" "$FILE"
  echo "=== product files that still differ from main"
  git diff --name-status $MAIN -- $(cat product.txt)
  echo "=== the case against part one's"
  git --no-pager diff --stat $PART_ONE -- "$FILE"
  for round in 1 2 3; do
    echo "=== main's product, round $round"
    run "$CASE"
    places
    if grep -aqE "^test .*::$CASE \.\.\. FAILED|^test result: FAILED\. 0 passed; 1 failed" run.log &&
      places | grep -aq "the core started .* where a key pays"; then echo "MAIN red at the start: $CASE, round $round"
    else echo "MAIN NOT RED AT THE START: $CASE, round $round"; bad=1; fi
  done
  ;;
esac
exit "$bad"
