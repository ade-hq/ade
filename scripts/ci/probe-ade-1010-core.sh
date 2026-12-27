#!/usr/bin/env bash
set -euo pipefail

core=crates/ade-core/src
gate=$core/accounts/gate.rs
roles=$core/pty/lifecycle/roles.rs
controls=$(mktemp -d)
files=()
failed=0
trap 'for file in "${files[@]}"; do git restore -- "$file"; done; rm -rf "$controls"' EXIT

replace() {
  local file=$1
  files+=("$file")
  python3 - "$@" <<'PY'
from pathlib import Path
import sys

path, old, new, *count = sys.argv[1:]
file = Path(path)
source = file.read_text(encoding="utf-8")
assert source.count(old) == int((count or ["1"])[0]), (path, old)
file.write_text(source.replace(old, new), encoding="utf-8", newline="\n")
PY
}

red() {
  local case_name=$1 marker=$2 second_marker=${3:-}
  local log="$controls/$case_name.log" code=0
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$case_name" -- --nocapture >"$log" 2>&1 || code=$?
  cat "$log"
  for file in "${files[@]}"; do git restore -- "$file"; done
  files=()
  if [[ "$code" == 101 ]] &&
    grep -F "thread '" "$log" | grep -F "::$case_name' " &&
    grep -F -- "$marker" "$log" &&
    { [[ -z "$second_marker" ]] || grep -F -- "$second_marker" "$log"; }; then
    printf 'Named red confirmed: %s\n' "$case_name"
  else
    printf '::error::Control did not reach the named assertion: %s (exit %s)\n' "$case_name" "$code"
    failed=$((failed + 1))
  fi
}

room_control() {
  replace "$core/accounts/mod.rs" $'else {\n                    return Ok(());\n                };\n                if found.details.contains_key("confirm_full_limit")' $'else {\n                    continue;\n                };\n                if found.details.contains_key("confirm_full_limit")'
  red a_project_without_a_plan_offers_only_its_sole_eligible_full_account 'room: ' 'choice.rs:1250:'
}

if [[ ${1:-} == no-default ]]; then
  room_control
  test "$failed" = 0
  exit
fi

replace "$gate" '&& refresh_full_before_press(self, &row, at)' '&& id.is_empty()'
red a_stale_full_codex_reading_is_checked_on_offer_and_on_confirmation 'a stale full reading needs a live offer on this press'

replace "$core/accounts/limits.rs" $'if windows.is_none()\n                && beside == Beside::Start' $'if windows.is_some()\n                && beside == Beside::Start'
red a_codex_probe_without_an_answer_reoffers_the_saved_full_reading 'the unanswered question must leave the saved offer'

replace "$core/pty/lifecycle/handovers.rs" $'            if let Some(account) = &successor.account {\n                service.check_handover_full_limit(&account.account_id)?;\n            }\n' ''
red a_full_handover_target_without_a_plan_is_refused_before_the_stop 'the handover must stop at the vendor gate'

room_control

replace "$roles" $'                        if matches!(gates, Gates::PressedAtFull(_)) {\n                            return Err(invalid("/args/confirm_full_limit"));\n                        }\n                        if binding.client' '                        if binding.client'
red an_implicit_move_cannot_use_full_consent_from_a_resume 'choice.rs:1429:' 'right: "/args/confirm_full_limit"'

replace "$gate" '                if let Some(refusal) = full_press_refusal(self, &row, at, gates) {' $'                if matches!(gates, Gates::PressedAtFull(_))\n                    && project_plan(&store, project.map(|id| store.project(id)).transpose().map_err(store_error)?.flatten().as_ref(), None).map_err(store_error)?\n                        .is_some_and(|plan| managed::entry(&plan, id).is_none())\n                {\n                    return Err(super::unusable(id, "outside_plan"));\n                }\n                if let Some(refusal) = full_press_refusal(self, &row, at, gates) {'
red a_named_full_account_outside_the_plan_can_start_without_saving_a_choice 'outside_plan' 'tests.rs:760:'

replace "$gate" $'        (confirmation.confirm_extra_charge || !full_limit_may_charge(row))\n            && full_confirmation_reading(service, row)' '        full_confirmation_reading(service, row)'
red a_full_codex_subscription_without_a_plan_reports_possible_or_unknown_credits 'limit consent without the extra charge must be refused'

replace "$roles" 'let named = args.account_id.is_some() && args.confirm_full_limit.is_none();' 'let named = args.account_id.is_some();' 2
replace "$roles" $'            && args.confirm_full_limit.is_none()\n            && launch.role.local.is_none();' '            && launch.role.local.is_none();'
replace "$roles" 'if pristine_account.is_some() || args.confirm_full_limit.is_some() {' 'if pristine_account.is_some() {'
red a_named_full_account_outside_the_plan_can_start_without_saving_a_choice 'left: Some(' 'right: None'

replace "$gate" $'        if !gates.confirms_full_reading(service, row) {\n            found.push(Check {' $'        if gates.confirms_full_reading(service, row) {\n            found.clear();\n        } else {\n            found.push(Check {'
red confirming_a_full_reading_does_not_lift_the_ceiling_share_or_hold 'ceiling, confirm=true:'

replace "$core/pty/lifecycle/roles/window_close.rs" '&& cause.code == ErrorCode::AccountUnusable' '&& cause.code != ErrorCode::AccountUnusable'
red a_restored_limit_without_a_plan_offers_confirmation 'left: String("vendor_limit_reached")' 'right: "restore_limit"'

replace "$gate" '== Some(fresh)' '== Some("")'
red a_full_answer_read_by_this_press_is_distinguished_from_the_saved_reading 'the answer asked by this press is fresh'

replace "$gate" '!full_limit_key(service, row) && parse_limit_timestamp(&reading.read_at).is_some()' 'row.account.client == AccountClient::ClaudeCode && !full_limit_key(service, row) && parse_limit_timestamp(&reading.read_at).is_some()'
red a_full_antigravity_usage_answer_requires_a_persons_confirmation 'the stored Antigravity answer must offer confirmation'

test "$failed" = 0
