#!/usr/bin/env bash
set -euo pipefail

phase=$1
arm=${2:-candidate}
cargo_args=(--locked -p ade-core --features sandbox)

if [[ "$phase" == prepare ]]; then
  git fetch --depth=1 origin "$PRODUCT"
  git diff --exit-code "$PRODUCT" -- crates contracts docs ui
  if [[ "$arm" == before ]]; then
    git fetch --depth=1 origin "$BEFORE"
    git restore --source="$BEFORE" --worktree -- crates contracts docs ui
    git restore --source="$PRODUCT" --worktree -- crates/ade-core/src/ipc/control/tests/account_plan/shared_codex_home.rs
    git diff --exit-code "$PRODUCT" -- crates/ade-core/src/ipc/control/tests/account_plan/shared_codex_home.rs
    git diff --exit-code "$BEFORE" -- crates contracts docs ui ":(exclude)crates/ade-core/src/ipc/control/tests/account_plan/shared_codex_home.rs"
  fi
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${cargo_args[@]}" --tests -- -D warnings
  if [[ "$arm" == candidate ]]; then
    cargo clippy --locked -p ade-core --features test-loopback,sandbox --tests -- -D warnings
  fi
  exit
fi

mkdir -p proof-logs
failed=0
prefix=ipc::control::tests::account_plan::shared_codex_home
source=crates/ade-core/src/ipc/control/tests/account_plan/shared_codex_home.rs

record() {
  local name=$1
  shift
  logfile="proof-logs/$name.log"
  status=0
  "$@" 2>&1 | tee "$logfile" || status=$?
}

case "$phase" in
  focused)
    names=(
      a_codex_resume_after_adoption_names_the_payer_at_a_full_limit
      a_codex_resume_after_adoption_names_the_payer_at_an_unknown_limit
      a_codex_resume_after_adoption_omits_a_verified_subscription_payer
    )
    for name in "${names[@]}"; do
      record "$name" cargo test "${cargo_args[@]}" --lib -- "$prefix::$name" --exact --nocapture
      if [[ "$arm" == before && "$name" == *names_the_payer* ]]; then
        if [[ "$status" != 101 ]] ||
          ! grep -F "thread '$prefix::$name' " "$logfile" |
            grep -F -e "panicked at $source:" -e "panicked at ${source//\//\\}:" ||
          ! grep -F "the resumed conversation's payer must be in the offer" "$logfile" ||
          ! grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$logfile"; then
          failed=1
        fi
      elif [[ "$status" != 0 ]] || ! grep -E '^test result: ok\. 1 passed; 0 failed;' "$logfile"; then
        failed=1
      fi
    done
    ;;
  *)
    exit 64
    ;;
esac
exit "$failed"
