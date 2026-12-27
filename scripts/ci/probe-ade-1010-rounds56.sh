#!/usr/bin/env bash
set -euo pipefail

core=crates/ade-core/src
gate=$core/accounts/gate.rs
roles=$core/pty/lifecycle/roles.rs
plan=$core/pty/lifecycle/managed_plan.rs
base=cd636755ab9078e1bd8afa8e40cbd6699bab03e3
qwen=an_old_undated_qwen_limit_uses_the_persons_charge_terms
claude=an_old_undated_unaskable_claude_limit_uses_the_persons_charge_terms
binding=a_named_full_account_outside_the_plan_can_start_without_saving_a_choice
move=an_implicit_move_cannot_use_full_consent_from_a_resume
room=an_unnamed_all_accounts_start_offers_no_full_account_beside_room
by_hand=the_plan_names_the_by_hand_account_instead_of_offering_a_full_one
work=$(mktemp -d)
files=()
failed=0
trap 'for file in "${files[@]}"; do git restore -- "$file"; done; rm -rf "$work"' EXIT

green() {
  local target=$1 filter=$2 count=$3 log="$work/$2.log"
  local -a selection=(--lib)
  if [[ "$target" != lib ]]; then
    selection=(--test "$target")
  fi
  if cargo test --locked -p ade-core --features test-loopback,sandbox "${selection[@]}" "$filter" -- --nocapture 2>&1 | tee "$log" &&
    [[ "$(grep -Ec '^(test )?.*::[^ ]+ .* ok$' "$log")" == "$count" ]] &&
    grep -F "test result: ok. $count passed; 0 failed;" "$log"; then
    printf 'Passed %s: %s (%s cases)\n' "$target" "$filter" "$count"
  else
    printf '::error::Unexpected result for %s: %s (expected %s cases)\n' "$target" "$filter" "$count"
    failed=$((failed + 1))
  fi
}

replace() {
  files+=("$1")
  python3 - "$@" <<'PY'
from pathlib import Path
import sys

path, old, new = sys.argv[1:]
file = Path(path)
source = file.read_text(encoding="utf-8")
assert source.count(old) == 1, (path, old)
file.write_text(source.replace(old, new), encoding="utf-8", newline="\n")
PY
}

red() {
  local case_name=$1 marker=$2 log="$work/$1.log" code=0
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$case_name" -- --nocapture >"$log" 2>&1 || code=$?
  cat "$log"
  for file in "${files[@]}"; do git restore -- "$file"; done
  files=()
  if [[ "$code" == 101 ]] &&
    grep -F "thread '" "$log" | grep -F "::$case_name' " &&
    grep -F -- "$marker" "$log"; then
    printf 'Named red confirmed: %s\n' "$case_name"
  else
    printf '::error::Control did not reach the named assertion: %s (exit %s)\n' "$case_name" "$code"
    failed=$((failed + 1))
  fi
}

case "${1:?Choose positive or controls}" in
  positive)
    for case_name in "$qwen" "$claude" "$binding" "$move" "$room" "$by_hand"; do
      green lib "$case_name" 1
    done
    green lib account_plan::window_close:: 9
    green claude_adapter role_tabs::window_close:: 7
    ;;
  controls)
    for case_name in "$qwen" "$claude"; do
      git restore --source="$base" -- "$gate"
      files+=("$gate")
      red "$case_name" 'the stale undated reading must be offered with its original time'
      replace "$gate" 'if held.is_some() || stale_undated_full(service, row, at) {' 'if held.is_some() {'
      red "$case_name" 'a known free account must start without confirmation'
    done

    replace "$roles" $'            && args.confirm_full_limit.is_none()\n            && launch.role.local.is_none();' $'            && launch.role.local.is_none();'
    red "$binding" 'a confirmed start must save no role account'

    replace "$roles" 'if pristine_account.is_some() || args.confirm_full_limit.is_some() {' 'if pristine_account.is_some() {'
    red "$binding" 'a confirmed relaunch must save no role account'

    replace "$roles" 'if moved || route.as_ref().is_some_and(|route| route.pick.is_some()) {' 'if route.as_ref().is_some_and(|route| route.pick.is_some()) {'
    red "$move" 'an unconfirmed implicit move must not offer full-limit confirmation'

    replace "$plan" $'            None => {\n                failure.message = "Choose an eligible account for this start".into();\n                failure.details.clear();\n                return Err(failure);\n            }\n' ''
    red "$room" 'ClaudeCode room candidate must suppress the full offer'

    replace "$plan" $'        Some(wanted) => wanted == client,\n        None => options.iter().any(|option| option.client == client),' $'        Some(wanted) => wanted == client,\n        None => options.iter().any(|option| option.client == client && client == row.account.client),'
    red "$room" 'Codex room candidate must suppress the full offer'

    replace "$plan" $'        if failure.details.contains_key("by_hand") {\n            return Ok(None);\n        }\n' ''
    red "$by_hand" 'a by-hand room account must suppress the full offer'
    ;;
  *)
    printf 'Unknown probe half: %s\n' "$1" >&2
    exit 2
    ;;
esac
test "$failed" = 0
