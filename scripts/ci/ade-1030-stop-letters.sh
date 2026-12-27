#!/usr/bin/env bash
set -euo pipefail

tests=crates/ade-core/src/ipc/control/tests
press="$tests/account_plan/standing/stopped_work/orderly_stop/failed_press.rs"
billing="$tests/account_plan/standing/stopped_work/orderly_stop/silent_sign_in/by_name.rs"
result=0

passed() {
    local name=$1 log
    log=$(mktemp)
    if cargo test --locked -p ade-core --lib "$name" -- --nocapture --test-threads=1 2>&1 | tee "$log" &&
       grep -Eq '^running 1 test[[:space:]]*$' "$log" &&
       grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored' "$log"; then
        printf 'Passed %s\n' "$name"
    else
        printf 'Failed or missing case: %s\n' "$name"
        result=1
    fi
    rm -f "$log"
}

failed_at() {
    local name=$1 file=$2 assertion=$3 log line
    line=$(awk -v needle="$assertion" '
        /assert(_eq)?!\(/ { assertion = NR }
        index($0, needle) { print assertion }
    ' "$file")
    [[ "$line" =~ ^[0-9]+$ ]]
    log=$(mktemp)
    if cargo test --locked -p ade-core --lib "$name" -- --nocapture --test-threads=1 2>&1 | tee "$log"; then
        printf 'Unexpected pass: %s\n' "$name"
        result=1
    elif grep -Eq '^running 1 test[[:space:]]*$' "$log" &&
         grep -Fq 'test result: FAILED. 0 passed; 1 failed; 0 ignored' "$log" &&
         grep -Fq "${file#crates/ade-core/}:$line:" "$log"; then
        printf 'Expected failure: %s at %s:%s\n' "$name" "$file" "$line"
    else
        printf 'Control failed away from %s:%s or did not run: %s\n' "$file" "$line" "$name"
        result=1
    fi
    rm -f "$log"
}

case "${1:?pass baseline or candidate}" in
    baseline)
        base=cb0cdbfdfc4abce52c1fd0ce50552459535f6869
        git merge-base --is-ancestor "$base" HEAD
        mapfile -t product < <(git diff --name-only "$base" HEAD -- crates/ade-core/src | grep -v '/tests/')
        test "${#product[@]}" -gt 0
        trap 'git restore -- "${product[@]}"' EXIT
        git restore --source "$base" -- "${product[@]}"
        cargo test --locked -p ade-core --lib --no-run
        failed_at a_press_that_starts_nobody_keeps_the_reason_and_sends_one_letter "$press" 'assert!(told[1].1.contains(BOTH_STARTS_FAILED)'
        failed_at a_failed_press_after_the_persons_stop_names_both_accounts_once "$press" 'assert_eq!(told.len(), already_told.len() + 1'
        failed_at a_stop_letter_names_the_key_on_the_only_spare "$billing" 'mail.contains(MAIL_KEY),'
        failed_at a_stop_letter_names_possible_extra_charges "$billing" 'mail.contains(MAIL_POSSIBLE),'
        failed_at a_stop_letter_names_unchecked_extra_charges "$billing" 'mail.contains(MAIL_UNCHECKED),'
        failed_at a_stop_letter_names_each_spare_with_its_own_reason "$billing" 'mail.contains("No other account can take it by itself."),'
        failed_at a_stop_letter_says_when_the_decision_left_no_reason "$tests/stop_reasons.rs" 'the letter must say the reason is unknown:'
        passed a_stop_letter_still_says_when_all_accounts_are_full
        ;;
    candidate)
        cargo test --locked -p ade-core --lib --no-run
        while IFS= read -r name; do
            passed "$name"
        done <<'CASES'
a_press_that_starts_nobody_keeps_the_reason_and_sends_one_letter
a_failed_press_after_the_persons_stop_names_both_accounts_once
a_second_press_with_the_same_end_sends_no_second_letter
a_press_that_is_refused_before_a_start_tells_nobody
a_stop_that_no_letter_told_of_gets_one_after_the_first_press_alone
a_start_that_works_after_a_failed_press_takes_the_reason_away
after_a_failed_press_adehq_starts_nobody_by_itself
a_stop_letter_names_the_key_on_the_only_spare
a_stop_letter_names_possible_extra_charges
a_stop_letter_names_unchecked_extra_charges
a_stop_letter_names_each_spare_with_its_own_reason
a_stop_letter_still_says_when_all_accounts_are_full
a_stop_letter_says_when_the_decision_left_no_reason
an_agent_that_the_plan_stops_at_a_full_account_is_told_when_no_other_has_room
of_two_reasons_that_hold_at_once_only_the_higher_one_is_told
CASES
        ;;
    *) exit 2 ;;
esac
exit "$result"
