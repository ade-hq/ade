#!/usr/bin/env bash
set -euo pipefail

binary=$1
logs=$2
mkdir -p "$logs"
namespace='ipc::control::tests::account_plan::key_sign_in'
bad=0
run_case() {
  local case_name=$1
  local expected=$2
  local output="$logs/$case_name.log"
  local group="${3:-codex_check::balance}"
  local name="$namespace::$group::$case_name"
  local status=0
  "$binary" "$name" --exact --test-threads=1 --nocapture 2>&1 | tee "$output" || status=$?
  if ! grep -Fxq 'running 1 test' "$output"; then
    printf 'result %s did not run exactly one case\n' "$case_name"
    bad=1
  elif [[ $expected == green ]]; then
    if [[ $status == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed' "$output"; then
      printf 'result %s control green\n' "$case_name"
    else
      printf 'result %s control failed\n' "$case_name"
      bad=1
    fi
  elif [[ $status == 101 ]] &&
    grep -Fq 'test result: FAILED. 0 passed; 1 failed' "$output" &&
    grep -Fxq "    $name" "$output" &&
    grep -Eq "$expected" "$output"; then
    printf 'result %s intended red\n' "$case_name"
  else
    printf 'result %s missed the intended assertion\n' "$case_name"
    bad=1
  fi
}

run_case a_codex_subscription_quota_failure_stays_at_its_subscription_limit green
run_case a_short_codex_rate_limit_on_a_linked_key_does_not_become_a_balance_wait green
run_case a_codex_quota_failure_waits_for_the_linked_key_account 'an exhausted linked key waits for a person'
run_case a_codex_balance_wait_keeps_letters_in_the_queue 'the sender can see why the letter is waiting'
run_case a_codex_linked_key_balance_wait_has_no_automatic_reset 'a balance wait sets no subscription reset'
run_case two_codex_agents_on_one_exhausted_key_send_one_account_notice 'right: "key_balance"'
run_case a_codex_balance_refusal_moves_only_to_a_proven_subscription_when_enabled 'the exhausted key moved to the proven subscription|right: "key_balance"'
run_case a_person_continuing_a_codex_balance_wait_releases_one_letter_until_a_new_refusal 'the exhausted key holds the letter for the person'
run_case replacing_a_codex_key_clears_the_wait_for_the_previous_keys_balance 'right: "key_balance"'
run_case a_codex_balance_wait_sends_no_vendor_request_across_looks_and_restart 'the zero requests were observed during a balance hold'
run_case a_codex_api_key_spend_limit_waits_for_the_linked_key_account 'a linked Codex spend-limit refusal waits for a person'
run_case a_codex_project_spend_limit_waits_for_the_linked_key_account 'a linked Codex spend-limit refusal waits for a person'
run_case a_codex_organization_spend_limit_waits_for_the_linked_key_account 'a linked Codex spend-limit refusal waits for a person'
run_case a_claude_billing_failure_waits_only_for_a_linked_key_account 'the measured Claude billing failure waits on the linked key account' claude_balance
exit "$bad"
