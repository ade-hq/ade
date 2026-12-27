#!/usr/bin/env bash
set -euo pipefail

candidate=$(git rev-parse HEAD^)
base=$(git rev-parse "$candidate^")
test "$base" = 0057e8f73f398ffb34bee174d461d6e5fc804b06
prefix=ipc::control::tests::account_plan::standing::stopped_work::no_account::
source=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs

case_names=(
    the_limit_tab_follows_a_subscription_becoming_a_key
    the_limit_tab_follows_a_retired_profile
    the_limit_tab_follows_a_new_subscription_without_a_sign_in_answer
)
patch_names=(kind profile added)
messages=(
    'ADE-1032 kind change sends one manual-start answer'
    'ADE-1032 profile retirement sends one manual-start answer'
    'ADE-1032 new subscription clears the manual-start answer once'
)
expected=('[Bool(false)]' '[Bool(false)]' '[Null]')

cargo_run() {
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- "$prefix$1" --exact --nocapture
}

failed=0
for case_name in "${case_names[@]}"; do
    echo "Candidate $candidate: $case_name"
    cargo_run "$case_name" || failed=1
done

check_control() {
    local index=$1 case_name message patch log line
    case_name=${case_names[$index]}
    message=${messages[$index]}
    patch="scripts/ci/ade-1032-${patch_names[$index]}.patch"
    log="$RUNNER_TEMP/ade-1032-$case_name.log"
    echo "Control without ${patch_names[$index]}: $case_name"
    git apply --unidiff-zero -R "$patch" || return 1
    local result=0
    cargo_run "$case_name" 2>&1 | tee "$log" || result=$?
    git apply --unidiff-zero "$patch" || return 1
    if (( result == 0 )); then
        echo "The control unexpectedly passed"
        return 1
    fi
    line=$(awk -v message="$message" '/assert_eq!/ { line=NR } index($0, message) { print line; exit }' "$source")
    tr '\\' / <"$log" | grep -E "thread '$prefix$case_name' \\([0-9]+\\) panicked at $source:$line:" &&
    sed -i 's/\r$//' "$log" &&
    grep -F 'assertion `left == right` failed: '"$message" "$log" &&
    grep -Fx '  left: []' "$log" &&
    grep -Fx " right: ${expected[$index]}" "$log" &&
    grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log"
}
for index in "${!case_names[@]}"; do
    check_control "$index" || failed=1
done
exit "$failed"
