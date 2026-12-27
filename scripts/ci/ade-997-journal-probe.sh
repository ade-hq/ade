#!/usr/bin/env bash
set -euo pipefail

candidate=$(git rev-parse HEAD^)
test "$(git rev-parse "$candidate^")" = "$ADE_997_OLD"
test_file=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs
last_successor=${ADE_997_CASE%::*}::the_limit_tab_follows_the_last_successor_leaving_the_plan
cargo_run() {
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- "$@"
}

if [[ $1 == standing ]]; then
    failed=0
    for round in 1 2; do
        for side in candidate baseline; do
            sha=$candidate
            [[ $side == candidate ]] || sha=$ADE_997_OLD
            git switch --detach "$sha"
            echo "::group::$ADE_997_PART round $round $side $sha"
            log="$RUNNER_TEMP/ade-997-$round-$side.log"
            result=0
            cargo_run ipc::control::tests::account_plan::standing:: --nocapture >"$log" 2>&1 || result=$?
            grep -E 'running [0-9]+ tests|the_limit_tab_follows_a_successor_without_a_retry_date .* (ok|FAILED)|test result:|FAILED|panicked at|left: \[Bool|right: \[Bool' "$log" || tail -100 "$log"
            # The baseline may fail at the known duplicate. Keep that result and fail for any other red.
            if (( result != 0 )); then
                if [[ $side == candidate ]] ||
                   ! grep -F 'left: [Bool(true), Bool(true)]' "$log" ||
                   ! grep -E "thread '$ADE_997_CASE' \([0-9]+\) panicked at .*no_account\.rs:554:" "$log" ||
                   ! grep -Eq 'test result: FAILED\. [0-9]+ passed; 1 failed;' "$log"; then
                    failed=1
                fi
            fi
            echo "::endgroup::"
        done
    done
    exit "$failed"
fi

patch_dir="$RUNNER_TEMP/ade-997-journal"
mkdir -p "$patch_dir"
cp scripts/ci/ade-997-{hold-version-clock,event-sender-trace,last-successor-case}.patch "$patch_dir"
git switch --detach "$candidate"
cargo_run events::tests:: --nocapture
cargo_run ipc::control::tests::account_plan::standing::stopped_work::no_account::the_limit_tab_ --nocapture

git apply "$patch_dir/ade-997-hold-version-clock.patch"
cargo_run "$ADE_997_CASE" --exact --nocapture
git apply -R "$patch_dir/ade-997-hold-version-clock.patch"

git switch --detach "$ADE_997_OLD"
git apply --unidiff-zero "$patch_dir/ade-997-last-successor-case.patch"
log="$patch_dir/old-last-successor.log"
if cargo_run "$last_successor" --exact --nocapture 2>&1 | tee "$log"; then
    echo "The old tree unexpectedly sent the last-successor answer"
    exit 1
fi
line=$(awk '/assert_eq!/ { line=NR } /removing the last eligible successor sends one manual-start answer/ { print line; exit }' "$test_file")
grep -E "thread '$last_successor' \([0-9]+\) panicked at .*no_account\.rs:$line:" "$log"
grep -F 'removing the last eligible successor sends one manual-start answer' "$log"
grep -F '  left: []' "$log"
grep -F ' right: [Bool(false)]' "$log"
grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log"

git apply -R --unidiff-zero "$patch_dir/ade-997-last-successor-case.patch"
git apply --unidiff-zero "$patch_dir/ade-997-event-sender-trace.patch"
git apply "$patch_dir/ade-997-hold-version-clock.patch"
log="$patch_dir/old-version-clock.log"
if cargo_run "$ADE_997_CASE" --exact --nocapture 2>&1 | tee "$log"; then
    echo "The held version clock did not reproduce the duplicate"
    exit 1
fi
source=crates/ade-core/src/pty/lifecycle/managed_plan.rs
plan=$(awk '/^fn publish_waits\(/ { inside=1 } inside && /service\.pty\.publish_updated/ { print NR; exit }' "$source")
clock=$(grep -nF 'service.pty.publish_updated(service, store, row.clone())?;' "$source" | cut -d: -f1)
rows=$(grep -F 'ADE-997 tab' "$log" | grep -F 'answer=Some(true)')
printf '%s\n' "$rows"
test "$(printf '%s\n' "$rows" | wc -l)" -eq 2
printf '%s\n' "$rows" | sed -n '1p' | tr '\\' / | grep -F "$source:$plan:"
printf '%s\n' "$rows" | sed -n '2p' | tr '\\' / | grep -F "$source:$clock:"
grep -E "thread '$ADE_997_CASE' \([0-9]+\) panicked at .*no_account\.rs:554:" "$log"
grep -F '  left: [Bool(true), Bool(true)]' "$log"
grep -F ' right: [Bool(true)]' "$log"
grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log"
