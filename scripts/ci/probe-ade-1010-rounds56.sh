#!/usr/bin/env bash
set -euo pipefail

core=crates/ade-core/src
roles=$core/pty/lifecycle/roles.rs
plan=$core/pty/lifecycle/managed_plan.rs
move=an_implicit_move_cannot_use_full_consent_from_a_resume
handover=a_full_handover_target_without_a_plan_is_refused_before_the_stop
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
    for case_name in "$move" "$handover" "$by_hand"; do
      green lib "$case_name" 1
    done
    green lib account_plan::window_close:: 10
    green claude_adapter role_tabs::window_close:: 7
    ;;

  controls)
    remove_move_check() {
      replace "$roles" $'        if gates == Gates::Pressed\n            && let Some(target) = &moved_to\n        {\n            service.check_full_limit_without_confirmation(target)?;\n        }\n' ''
    }
    remove_move_check
    red "$move" 'the full target must refuse the implicit move before checking its transcript'

    remove_move_check
    replace "$roles" 'if moved_to.is_some() || route.as_ref().is_some_and(|route| route.pick.is_some()) {' 'if route.as_ref().is_some_and(|route| route.pick.is_some()) {'
    red "$move" 'an unconfirmed implicit move must not offer full-limit confirmation'

    replace "$plan" $'        if failure.details.contains_key("by_hand") {\n            return Ok(None);\n        }\n' ''
    replace "$plan" $'            let Some(mut refusal) = refusal else {\n                return Ok(None);\n            };' $'            let Some(mut refusal) = refusal else {\n                continue;\n            };'
    red "$by_hand" 'a by-hand room account must suppress the full offer'
    ;;
  *)
    printf 'Unknown probe half: %s\n' "$1" >&2
    exit 2
    ;;
esac
test "$failed" = 0
