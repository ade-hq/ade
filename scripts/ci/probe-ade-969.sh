#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only.
set -uo pipefail
failed=0
run() {
  echo "=== $*"
  cargo test --locked -p ade-core "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  grep -aE "^test result|^test .*(FAILED|paid_sign_in|a_key|key_pays)" run.log
  if ((status)); then
    if grep -q '^error' run.log; then grep -aA14 '^error' run.log | head -200; fi
    sed -n '/^failures:/,$p' run.log | grep -aE "^---- |panicked at|assertion |left|right|waiting for|error|^    |code" | cut -c1-600 | head -260
    failed=1
  fi
}
case $PART in
library) run --features sandbox --lib -- account_plan:: ;;
stores) run --features sandbox --lib -- store:: usage:: pick:: accounts:: wire:: ipc::tests introduction:: --skip account_plan:: ;;
rest)
  run --features sandbox --lib -- --skip account_plan:: --skip store:: --skip usage:: --skip pick:: \
    --skip accounts:: --skip wire:: --skip ipc::tests --skip introduction::
  ;;
files)
  names=()
  for file in crates/ade-core/tests/*.rs; do names+=(--test "$(basename "$file" .rs)"); done
  run --features test-loopback,sandbox --no-fail-fast "${names[@]}"
  ;;
clippy)
  cargo clippy --locked --workspace --all-targets -- -D warnings || failed=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || failed=1
  ;;
unit) bun run test:ui || failed=1 ;;
red)
  # The cases on the product as main has it: each has to fail as a test, not as a build.
  files=$(git diff --name-only "$BEFORE" HEAD -- crates/ade-core/src ui/src | grep -vE '/tests/|/tests\.rs|\.test\.ts')
  echo "$files"
  for file in $files; do
    if git cat-file -e "$BEFORE:$file" 2>/dev/null; then git checkout -q "$BEFORE" -- "$file" || exit 1; fi
  done
  run --features sandbox --lib -- paid_sign_in a_key_pays projects_settings_choose_a_key signed_in_with_a_key
  bun run test:ui billing-text 2>&1 | tail -60
  failed=0
  ;;
esac
exit "$failed"
