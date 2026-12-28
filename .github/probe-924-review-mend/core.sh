#!/usr/bin/env bash
set -euo pipefail

arm=$1
scope=ipc::control::tests::account_plan::key_sign_in
run_case() {
  local name=$1 expected=$2 log status=0
  log=$(mktemp)
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- \
    "$scope::$name" --exact --nocapture >"$log" 2>&1 || status=$?
  cat "$log"
  grep -Fx 'running 1 test' "$log"
  if [[ $arm == red ]]; then
    test "$status" -eq 101
    grep -F 'test result: FAILED. 0 passed; 1 failed' "$log"
    grep -Fx "    $scope::$name" "$log"
    grep -F "$expected" "$log"
  else
    test "$status" -eq 0
    grep -F 'test result: ok. 1 passed; 0 failed' "$log"
  fi
}

run_case repairing_a_key_updates_a_lost_tab_in_a_window_after_core_restart \
  'the open window hears that the lost tab'
run_case the_key_refusal_fields_require_both_agents_and_accounts \
  'the account reference needs both features'
if [[ $arm == head ]]; then
  run_case codex_check::a_codex_subscription_or_a_persons_stop_does_not_send_a_key_check ''
fi
