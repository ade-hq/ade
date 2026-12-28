#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core --features sandbox --test conformance)

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  if [[ "$arm" == before ]]; then
    git fetch --depth=1 origin "$BEFORE"
    git restore --source="$BEFORE" --worktree -- contracts/core-ipc/accounts.valid.json contracts/core-ipc/common.schema.json ui/src/ipc/wire.generated.ts
    git diff --exit-code "$BEFORE" -- crates contracts ui
  fi
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${args[@]}" -- -D warnings
  exit
fi

[[ "$phase" == conformance ]]
mkdir -p proof-logs
failed=0
for name in core_ipc_conformance session_examples_drive_the_service_dispatcher_and_its_strict_outputs; do
  file="proof-logs/$name.log"
  status=0
  cargo test "${args[@]}" -- "$name" --exact --nocapture 2>&1 | tee "$file" || status=$?
  if [[ "$arm" == before ]]; then
    case "$name" in
      core_ipc_conformance) expected='no_account account error strict encoded output:' ;;
      session_examples_drive_the_service_dispatcher_and_its_strict_outputs) expected='operation.get request: jsonschema validation failed' ;;
    esac
    if [[ "$status" != 101 ]] ||
      ! grep -F "thread '$name'" "$file" ||
      ! grep -F "$expected" "$file" ||
      ! grep -F 'DetailsByCode/properties/details/unevaluatedProperties' "$file" ||
      ! grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$file"; then
      failed=1
    fi
  elif [[ "$status" != 0 ]] || ! grep -E '^test result: ok\. 1 passed; 0 failed;' "$file"; then
    failed=1
  fi
done
exit "$failed"
