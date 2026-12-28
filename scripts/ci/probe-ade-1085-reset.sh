#!/usr/bin/env bash
set -euo pipefail

arm=$1
base=400448a6aec8f13cd9c035ebb86b9f2ba4068542
core=crates/ade-core/src
plan=ipc::control::tests::account_plan
stopped=$plan::standing::stopped_work::no_account
launch=$plan::failed_answers::launch_roads
scenes=$core/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs
tab_case=$stopped::losing_a_timed_reset_sends_one_undecided_tab_answer_on_the_same_account
own_case=$stopped::the_recovery_names_only_another_accounts_known_limit_reset
sign_in=$stopped::a_paid_source_asks_for_sign_in_again_before_another_accounts_reset
proof=$launch::a_paid_source_asks_antigravity_again_before_another_accounts_reset
log="$RUNNER_TEMP/ade-1085-case.log"

run_case() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$1" -- --exact --nocapture 2>&1 | tee "$log"
}

red_at() {
  local name=$1 line=$2
  if run_case "$name"; then
    printf 'ERROR: control passed: %s\n' "$name"
    return 2
  fi
  grep -Fx 'running 1 test' "$log"
  grep -F "test $name ... FAILED" "$log"
  grep -F "$line" "$log"
  printf 'Observed the intended failure in %s\n' "$name"
}

case "$arm" in
  product)
    names=("$tab_case" "$own_case" "$proof")
    if [[ $RUNNER_OS == Linux ]]; then
      names+=("$sign_in")
    else
      printf 'Not run on Windows (has_a_probe): %s\n' "$sign_in"
    fi
    result=0
    for name in "${names[@]}"; do
      run_case "$name" || result=1
      grep -Fx 'running 1 test' "$log" || result=1
      grep -F "test $name ... ok" "$log" || result=1
    done
    exit "$result"
    ;;
  no-tab)
    git restore --source="$base" -- "$core/supervisor/duty.rs"
    red_at "$tab_case" 'the open tab loses the timed answer exactly once'
    ;;
  sign-in-only)
    git restore --source="$base" -- "$core/pty/lifecycle/roles/recovery.rs"
    line=$(grep -n -F 'Some("sign_in_check"),' "$scenes" | cut -d: -f1)
    red_at "$sign_in" "no_account.rs:$((line - 2)):"
    ;;
  no-followup)
    git restore --source="$base" -- "$core/pty/lifecycle/roles/recovery.rs"
    red_at "$proof" 'the proof wait keeps its own reason beside a later reset'
    if [[ $RUNNER_OS == Linux ]]; then
      line=$(grep -n 'Some\("sign_in_check"\),' "$scenes" | cut -d: -f1)
      red_at "$sign_in" "no_account.rs:$((line - 2)):"
    else
      printf 'Not run on Windows (has_a_probe): %s\n' "$sign_in"
    fi
    ;;
  own-reset)
    node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const path = "crates/ade-core/src/store/recovery.rs";
const input = readFileSync(path, "utf8");
const guard = `            && let Some(own) =
                self.claude_account(&episode.terminal_id, episode.current_generation)?
            && own.account_id != *account
`;
if (input.split(guard).length !== 2) throw new Error("Expected one own-account comparison");
writeFileSync(path, input.replace(guard, ""));
JS
    line=$(grep -n -F 'assert!(own.get("waiting_reset_account_id").is_none()' "$scenes" | cut -d: -f1)
    red_at "$own_case" "no_account.rs:$line:"
    ;;
esac
# The mutation jobs must be red even after proving precisely where they fail.
exit 1
