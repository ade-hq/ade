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

run_case claude_introduction_uses_the_same_budget_as_the_previous_handover_question "Claude's introduction did not end within the remaining handover budget"

echo "$proved/1 named baseline failures, $invalid invalid"
if [[ $invalid != 0 || $proved != 1 ]]; then exit 2; fi
exit 1
