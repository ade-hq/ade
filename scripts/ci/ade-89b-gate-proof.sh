#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
cargo_args=(--locked -p ade-core --features test-loopback,sandbox)

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$ADE_89B_PRODUCT" -- crates contracts ui
  case "$arm" in
    candidate) ;;
    before)
      git restore --source="$ADE_89B_BASE" -- \
        crates/ade-core/src/accounts/{extra_usage,gate,unknown_limit}.rs \
        crates/ade-core/src/pty/lifecycle/{managed_plan,roles}.rs \
        crates/ade-core/src/pty/lifecycle/managed_plan/route.rs
      ;;
    before-credits-hash)
      git restore --source="$ADE_89B_BASE" -- crates/ade-core/src/accounts/unknown_limit.rs
      ;;
    *) exit 2 ;;
  esac
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${cargo_args[@]}" --tests -- -D warnings
  exit
fi

if [[ "$phase" != cases ]]; then
  exit 2
fi

gate=ipc::control::tests::account_plan::failed_answers::launch_roads::gate_proof
order=ipc::control::tests::account_plan::failed_answers::launch_roads::preflight_order
other=ipc::control::tests::account_plan::unknown_limit
path=crates/ade-core/src/ipc/control/tests/account_plan/failed_answers/launch_roads
result=0
mkdir -p probe-logs

run_case() {
  local name=$1 file=${2:-} sentence=${3:-} status=0
  local log="probe-logs/${name##*::}.log"
  printf '\n%s / %s\n' "$arm" "$name"
  cargo test "${cargo_args[@]}" --lib -- "$name" --exact --nocapture 2>&1 | tee "$log" || status=$?
  grep -Fx 'running 1 test' "$log" || result=1
  if [[ -z "$sentence" ]]; then
    if [[ "$status" != 0 ]]; then result=1; fi
    grep -F "test $name ... ok" "$log" || result=1
  else
    if [[ "$status" == 0 ]]; then result=1; fi
    grep -F "test $name ... FAILED" "$log" || result=1
    grep -F "$name' " "$log" | grep -F "panicked at $file:" || result=1
    grep -F "$sentence" "$log" || result=1
  fi
}

if [[ "$arm" == before-credits-hash ]]; then
  run_case "$gate::consent::unreadable_antigravity_credits_reoffer_the_unknown_limit_consent" \
    "$path/gate_proof/consent.rs" 'changed Antigravity settings must get a new offer'
  exit "$result"
fi

for name in \
  an_antigravity_resume_keeps_the_proof_from_an_unknown_sign_in \
  an_antigravity_plan_resume_keeps_the_proof_from_a_stale_full_reading; do
  if [[ "$arm" == before ]]; then
    run_case "$gate::$name" "$path/gate_proof.rs" "the gate's reading proves this subscription"
  else
    run_case "$gate::$name"
  fi
done
run_case "$gate::an_antigravity_resume_without_a_gate_proof_stays_refused"

if [[ "$arm" == before ]]; then
  run_case "$order::a_stop_during_antigravity_relaunch_preflight_wins" \
    "$path/preflight_order.rs" "the person's Stop wins"
  run_case "$order::a_removal_during_antigravity_start_preflight_wins" \
    "$path/preflight_order.rs" "the person's Removal wins"
  run_case "$order::two_antigravity_starts_take_the_same_role_turn_before_preflight" \
    "$path/preflight_order.rs" 'the first start must own the role while it asks'
  run_case "$gate::consent::a_saved_antigravity_resume_uses_a_persons_unknown_limit_consent_once" \
    "$path/gate_proof/consent.rs" "the person's confirmed saved account starts"
  run_case "$gate::consent::a_paid_antigravity_resume_requires_explicit_charge_consent" \
    "$path/gate_proof/consent.rs" 'the paid resume still needs explicit charge consent'
else
  run_case "$order::a_stop_during_antigravity_relaunch_preflight_wins"
  run_case "$order::a_removal_during_antigravity_start_preflight_wins"
  run_case "$order::two_antigravity_starts_take_the_same_role_turn_before_preflight"
  run_case "$gate::consent::a_saved_antigravity_resume_uses_a_persons_unknown_limit_consent_once"
  run_case "$gate::consent::a_paid_antigravity_resume_requires_explicit_charge_consent"
fi

for name in \
  changed_antigravity_credits_reoffer_the_unknown_limit_consent \
  changed_antigravity_cloud_reoffers_the_unknown_limit_consent \
  unreadable_antigravity_credits_reoffer_the_unknown_limit_consent; do
  if [[ "$arm" == before ]]; then
    run_case "$gate::consent::$name" "$path/gate_proof/consent.rs" \
      'changed Antigravity settings must get a new offer'
  else
    run_case "$gate::consent::$name"
  fi
done

run_case "$gate::consent::an_agent_cannot_use_a_persons_antigravity_unknown_limit_offer"
run_case "$gate::consent::task_dispatch_cannot_carry_a_persons_antigravity_unknown_limit_offer"
run_case "$gate::consent::recovery_cannot_carry_a_persons_antigravity_unknown_limit_offer"
run_case "$other::a_different_account_gets_its_own_unknown_limit_offer"
run_case "$other::a_saved_claude_resume_keeps_its_unknown_limit_consent"

if [[ "$arm" == candidate ]]; then
  run_case "${order%::preflight_order}::an_agents_new_session_reads_cold_antigravity_models_on_an_all_accounts_plan"
  for group in "$other::" full_limit "${order%::preflight_order}::" \
      'account_plan::choice::' 'announced_reset::vendor_window::'; do
    log="probe-logs/group-${group//::/-}.log"
    cargo test "${cargo_args[@]}" --lib -- "$group" --nocapture 2>&1 | tee "$log" || result=1
    grep -E '^running [1-9][0-9]* tests?$' "$log" || result=1
  done
fi
exit "$result"
