#!/usr/bin/env bash
set -euo pipefail

prefix=ipc::control::tests::account_plan
base=38dca1a9ce469c208a1a2476d24217d72c98f6a4
cargo_args=(--locked -p ade-core --features test-loopback,sandbox --lib)
log=$(mktemp)
trap 'rm -f "$log"' EXIT
failed=0

run_case() {
  local name="$prefix::$1" expected="${2:-}"
  local result=0
  cargo test "${cargo_args[@]}" "$name" -- --exact --nocapture >"$log" 2>&1 || result=$?
  cat "$log"
  if [[ -z "$expected" ]]; then
    if [[ "$result" != 0 ]] || ! grep -F "test $name ... ok" "$log"; then
      failed=1
    fi
  elif [[ "$result" != 101 ]] || ! grep -F "test $name ... FAILED" "$log" ||
       ! grep -F "$expected" "$log"; then
    failed=1
  fi
}

full_plan=choice::a_press_by_the_plan_refuses_a_stale_full_unchecked_account
handover=choice::a_handover_rechecks_a_named_or_default_account_after_confirmation
ceiling=choice::a_handover_names_the_ceiling_before_the_full_window
full_queue=dispatch_wake::a_full_paid_claude_account_does_not_restart_for_the_owners_queued_task
credit_flip=dispatch_wake::extra_usage_enabled_after_queueing_keeps_the_idle_claude_agent_running
approval=dispatch_wake::the_owners_billing_approval_starts_a_leads_queued_codex_task
saved_choice=choice::confirming_resume_keeps_the_saved_choice_outside_the_plan
changed_room=unknown_limit::changed_charge_terms_invalidate_the_unknown_offer_when_room_is_known
changed_unknown=unknown_limit::changed_charge_terms_invalidate_the_unknown_offer_on_all_accounts
unchanged_room=unknown_limit::unchanged_charge_terms_keep_the_unknown_offer_when_room_is_known

case "$1" in
  saved-choice)
    # The route is untouched in the delivery. Check the review's reported refusal first.
    run_case "$saved_choice" "confirmation must use the role's saved choice:"
    grep -F 'confirmation must use the role' "$log" |
      grep -F '"reason":"outside_plan"' || failed=1
    ;;
  current-saved-choice)
    vendor_window=standing::stopped_work::own_stops::announced_reset::vendor_window
    run_case "$saved_choice"
    run_case "$vendor_window::confirmed_resume_still_obeys_the_plan_and_role_choice"
    run_case "$vendor_window::a_confirmation_cannot_move_a_session_or_pay_by_key"
    ;;
  cases)
    for attempt in 1 2 3; do
      for name in "$full_plan" "$handover" "$ceiling" "$full_queue" "$credit_flip" "$approval"; do
        run_case "$name"
      done
    done
    ;;
  saved-choice)
    # The route is untouched in the delivery. Check the review's reported refusal first.
    run_case "$saved_choice" "confirmation must use the role's saved choice:"
    grep -F 'outside_plan' "$log" || failed=1
    ;;
  previous-unknown-guard)
    gate=crates/ade-core/src/accounts/gate.rs
    offer=crates/ade-core/src/accounts/unknown_limit.rs
    trap 'git restore -- "$gate" "$offer"; rm -f "$log"' EXIT
    python - "$gate" "$offer" <<'PY'
from pathlib import Path
import sys

gate, offer = map(Path, sys.argv[1:])
current = "    if !press.agrees(row)\n"
source = gate.read_text(encoding="utf-8")
assert source.count(current) == 1
gate.write_text(source.replace(current, "    if press.invalid(row)\n"), encoding="utf-8", newline="\n")

start = "impl Press {\n"
source = offer.read_text(encoding="utf-8")
assert source.count(start) == 1
previous = """    pub(crate) fn invalid(self, row: &AccountRecord) -> bool {
        self.terms.is_none() || Uuid::parse_str(&row.account.id).ok() != Some(self.account)
    }

"""
offer.write_text(source.replace(start, start + previous), encoding="utf-8", newline="\n")
PY
    for name in "$changed_room" "$changed_unknown"; do
      run_case "$name" "changed charge terms must refuse the old unknown-limit yes:"
      grep -F 'changed charge terms must refuse the old unknown-limit yes:' "$log" |
        grep -F '"ok":true' || failed=1
    done
    run_case "$unchanged_room"
    ;;
  previous)
    # Restore the reviewed product without touching the new tests. Reapply the
    # independent group 85 compile fix in the file this restoration also touched.
    git restore --source="$base" -- crates/ade-core/src/accounts/gate.rs \
      crates/ade-core/src/pty/lifecycle/{handovers,managed_plan,roles}.rs \
      crates/ade-core/src/pty/lifecycle/managed_plan/route.rs
    git show HEAD~2 -- crates/ade-core/src/pty/lifecycle/managed_plan.rs | git apply
    run_case "$full_plan" "a stale full account still blocks the plan:"
    run_case "$handover" "a full account must refuse after reading the pack"
    run_case "$ceiling" "the account's ceiling must take precedence"
    run_case "$full_queue" "the owner's queued dispatch must refuse:"
    run_case "$credit_flip" "the owner's queued dispatch must refuse:"
    run_case "$approval" "an approved queued Codex dispatch must be admitted:"
    ;;
  regression)
    for suite in full_limit unknown_limit dispatch_wake choice handovers paid_sign_in unseen_payer standing; do
      # Exercise the existing cases without including the conditional r9 B3 diagnosis.
      if ! cargo test "${cargo_args[@]}" "$prefix::" -- --list >"$log" 2>&1; then
        cat "$log"
        exit 1
      fi
      mapfile -t names < <(sed -n "s/^\($prefix::${suite}::.*\): test$/\1/p" "$log")
      if [[ "${#names[@]}" == 0 ]]; then
        # Some handover and full-limit cases live in sibling modules.
        if [[ "$suite" == handovers || "$suite" == full_limit ]]; then
          result=0
          cargo test "${cargo_args[@]}" "$suite" -- --nocapture >"$log" 2>&1 || result=$?
          cat "$log"
          if [[ "$result" != 0 ]] || ! grep -Eq 'running [1-9][0-9]* tests?' "$log"; then failed=1; fi
        else
          failed=1
        fi
        continue
      fi
      result=0
      cargo test "${cargo_args[@]}" "$prefix::${suite}::" -- --skip "$saved_choice" >"$log" 2>&1 || result=$?
      cat "$log"
      if [[ "$result" != 0 ]] || ! grep -Eq 'running [1-9][0-9]* tests?' "$log"; then failed=1; fi
    done
    ;;
  *) exit 2 ;;
esac
exit "$failed"
