#!/usr/bin/env bash
set -euo pipefail

phase=$1
cargo_args=(--locked -p ade-core --features sandbox)

if [[ "$phase" == prepare ]]; then
  git fetch --depth=1 origin "$PRODUCT"
  git diff --exit-code "$PRODUCT" -- crates contracts docs ui
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${cargo_args[@]}" --tests -- -D warnings
  cargo clippy --locked -p ade-core --features test-loopback,sandbox --tests -- -D warnings
  exit
fi

mkdir -p proof-logs
failed=0
prefix=ipc::control::tests::account_plan::shared_codex_home

record() {
  local name=$1
  shift
  logfile="proof-logs/$name.log"
  status=0
  "$@" 2>&1 | tee "$logfile" || status=$?
}

case "$phase" in
  neighbours)
    for filter in "$prefix::" full_limit relaunch; do
      record "${filter%%:*}" cargo test "${cargo_args[@]}" --lib --no-fail-fast -- "$filter" --nocapture
      if [[ "$status" != 0 ]] || ! grep -E '^test result: ok\. [1-9][0-9]* passed; 0 failed;' "$logfile"; then
        failed=1
      fi
    done
    ;;
  *)
    exit 64
    ;;
esac
exit "$failed"
