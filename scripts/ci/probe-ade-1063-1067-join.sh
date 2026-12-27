#!/usr/bin/env bash
# Probe for ADE-1063 and ADE-1067 joined with group 87, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(ok|FAILED)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -160; failed=1; fi
}
P=ipc::control::tests::account_plan
asks=the_client_is_asked_who_pays_right_before_the_line
silent=a_silent_client_holds_the_line_back_until_it_names_the_plan
minute=an_answer_of_this_minute_serves_the_line_while_the_same_sign_in_is_there
newer=the_newer_answer_counts_and_at_the_same_time_the_stricter_one
numbers=later_numbers_take_back_no_key_that_the_client_has_named
line=a_reset_writes_no_line_to_a_dialogue_where_no_settings_name_the_token
stored=a_reset_writes_no_line_to_a_dialogue_whose_client_confirms_the_stored_token
says=a_reset_writes_the_line_to_a_dialogue_whose_client_says_the_plan_over_a_stored_token
plan=a_reset_writes_the_line_to_a_dialogue_whose_client_names_the_plan_beside_a_stored_token
since=a_sign_in_after_the_answer_holds_the_line_until_the_plan_is_named_again
again=a_sign_in_that_changes_again_is_asked_about_a_minute_later
all="$asks $silent $minute $since $again $newer $numbers $line $stored $says $plan"
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1 ;;
cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- $all asked_before_the_line unnamed_token remembered:: asked_again signed_in_since dialogue billing_route refusal_letters extra_usage::review
  done ;;
standing) run --no-fail-fast --lib -- $P::standing ;;
paid) run --no-fail-fast --lib -- $P::paid_sign_in ;;
plan) run --no-fail-fast --lib -- $P --skip $P::standing --skip $P::paid_sign_in ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
