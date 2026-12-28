#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core)
if [[ "$RUNNER_OS" == Linux ]]; then
  args+=(--features sandbox)
fi

if [[ "$phase" == prepare ]]; then
  git fetch --depth=1 origin "$PRODUCT"
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  if [[ "$arm" == before ]]; then
    git fetch --depth=1 origin "$BEFORE"
    git restore --source="$BEFORE" --worktree -- crates/ade-core/src/pty/lifecycle/roles.rs
  fi
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

[[ "$phase" == cases ]]
mkdir -p proof-logs
prefix=ipc::control::tests::account_plan::shared_codex_home
names=(
  a_full_codex_limit_offer_names_the_conversation_payer
  an_unknown_codex_limit_offer_names_the_conversation_payer
  a_codex_start_from_history_names_the_payer_at_a_full_limit
  a_single_codex_agent_from_history_names_the_payer_at_a_full_limit
)
if [[ "$arm" == candidate ]]; then
  names+=(a_codex_start_from_history_offers_no_consent_at_an_unknown_limit)
fi

failed=0
source=crates/ade-core/src/ipc/control/tests/account_plan/shared_codex_home.rs
for name in "${names[@]}"; do
  file="proof-logs/$name.log"
  status=0
  cargo test "${args[@]}" --lib -- "$prefix::$name" --exact --nocapture 2>&1 |
    tee "$file" || status=$?
  if [[ "$arm" == before ]]; then
    if [[ "$status" != 101 ]] ||
      ! grep -F "thread '$prefix::$name' " "$file" |
        grep -F -e "panicked at $source:" -e "panicked at ${source//\//\\}:" ||
      ! grep -F 'assertion `left == right` failed: the limit offer must show the conversation payer' "$file" ||
      ! grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$file"; then
      failed=1
    fi
  elif [[ "$status" != 0 ]] || ! grep -E '^test result: ok\. 1 passed; 0 failed;' "$file"; then
    failed=1
  fi
done
exit "$failed"
