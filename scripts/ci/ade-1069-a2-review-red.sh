#!/usr/bin/env bash
set -uo pipefail

invalid=0
proved=0
run_case() {
    local name=$1 expected=$2 status=0
    local log="ade-1069-review-$name.log"
    cargo test --locked -p ade-core --lib --features sandbox "$name" -- --nocapture 2>&1 | tee "$log"
    status=${PIPESTATUS[0]}
    if [[ $status == 0 ]] ||
        ! grep -Fq "$expected" "$log" ||
        ! grep -Fq 'test result: FAILED. 0 passed; 1 failed;' "$log"; then
        echo "::error::$name did not fail at its named assertion"
        invalid=$((invalid + 1))
    else
        echo "Named baseline failure: $name"
        proved=$((proved + 1))
    fi
}

run_case a_codex_limit_prompt_hands_a_silent_successor_to_recovery 'the limit prompt stops after the only successor stays silent'
run_case a_codex_limit_prompt_tells_the_person_when_recovery_is_off 'the person was told the agent stopped without a successor'
run_case leaving_a_silent_handover_wait_gives_back_the_waited_time 'silence used the recovery deadline'
run_case leaving_a_silent_handover_wait_clears_its_notice_for_a_later_failure 'a later failure would look already delivered'
run_case a_held_claude_folder_wait_uses_the_remaining_handover_budget 'the handover kept waiting for the held folder beyond its budget'
run_case claude_introduction_uses_the_same_budget_as_the_previous_handover_question "Claude's introduction did not end within the remaining handover budget"
run_case a_silent_opencode_quota_identifies_the_program_at_the_handover_deadline "OpenCode's quota read did not report the silent program within the handover budget"

echo "$proved/7 named baseline failures, $invalid invalid"
if [[ $invalid != 0 || $proved != 7 ]]; then exit 2; fi
exit 1
