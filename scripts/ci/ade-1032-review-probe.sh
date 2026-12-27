#!/usr/bin/env bash
set -euo pipefail

candidate=$(git rev-parse HEAD^)
base=$(git rev-parse "$candidate^")
test "$base" = 99c4be21a7c268758b798b5489393cf74780c1d7
prefix=ipc::control::tests::account_plan::standing::stopped_work::no_account::
source=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs

cargo_run() {
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- "$prefix$1" --exact --nocapture
}

created=the_limit_tab_does_not_change_when_a_created_subscription_is_signed_out
imported=the_limit_tab_follows_a_subscription_added_by_import
failed=0
for case_name in \
    the_limit_tab_follows_a_subscription_becoming_a_key \
    the_limit_tab_follows_a_retired_profile \
    the_limit_tab_follows_a_new_subscription_without_a_sign_in_answer \
    "$created" "$imported"; do
    echo "Candidate $candidate: $case_name"
    cargo_run "$case_name" || failed=1
done

# Keep both new cases and use the original product for their two controls.
git restore --source="$base" --worktree -- \
    crates/ade-core/src/accounts/import.rs \
    crates/ade-core/src/accounts/mod.rs \
    crates/ade-core/src/accounts/sign_in.rs

check_control() {
    local case_name=$1 message=$2 actual=$3 expected=$4
    local log="$RUNNER_TEMP/ade-1032-$case_name.log" line result=0
    echo "Control $base: $case_name"
    cargo_run "$case_name" 2>&1 | tee "$log" || result=$?
    if (( result == 0 )); then
        echo "The control unexpectedly passed"
        return 1
    fi
    line=$(awk -v message="$message" '/assert_eq!/ { line=NR } index($0, message) { print line; exit }' "$source")
    tr '\\' / <"$log" | grep -E "thread '$prefix$case_name' \\([0-9]+\\) panicked at $source:$line:" &&
        sed -i 's/\r$//' "$log" &&
        grep -F 'assertion `left == right` failed: '"$message" "$log" &&
        grep -Fx "  left: $actual" "$log" &&
        grep -Fx " right: $expected" "$log" &&
        grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log"
}

check_control "$created" \
    'creating a signed-out subscription leaves the stopped tab alone' \
    '[Null, Bool(false)]' '[]' || failed=1
check_control "$imported" \
    'importing a subscription clears the manual-start answer once' \
    '[]' '[Null]' || failed=1
exit "$failed"
