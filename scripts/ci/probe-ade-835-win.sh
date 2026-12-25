#!/usr/bin/env bash
# ADE-835 on Windows, on a probe branch only: sixteen old cases with and without one setup line.
set -uo pipefail

m=ipc::control::tests::account_plan::standing::stopped_work::own_stops
cases=(
  "$m::an_agent_that_waits_past_its_reset_has_the_new_time_in_its_record"
  "$m::an_agent_whose_accounts_are_both_full_comes_back_where_room_is_first"
  "$m::an_agent_whose_left_account_stays_full_is_tried_again_where_the_move_put_it"
  "$m::signed_out::an_agent_whose_left_account_is_signed_out_after_its_reset_goes_on_on_the_other"
  "$m::an_agent_whose_try_began_before_the_room_was_read_still_comes_back"
  "$m::an_agent_whose_reset_is_proven_while_that_account_is_held_goes_on_on_the_other"
  "$m::an_agent_whose_first_account_stays_full_is_tried_once_for_each_reset"
  "$m::an_agent_whose_full_account_names_no_reset_is_tried_once_on_the_other"
  "$m::after_a_try::a_try_that_does_not_start_says_that_stop_again"
  "$m::after_a_try::a_failed_try_at_a_share_stop_says_that_stop_again"
  "$m::after_a_try::a_failed_try_at_a_vendor_limit_says_the_limit_again"
  "$m::after_a_try::a_failed_try_after_the_reset_was_told_tells_nothing_more"
  "$m::after_a_try::a_recovery_that_gives_up_without_a_client_says_the_stop"
  "$m::after_a_try::a_time_learnt_after_a_failed_try_follows_into_the_record"
  "$m::after_a_try::a_failed_try_of_an_agent_without_an_account_says_so_again"
  "$m::after_a_try::a_try_that_shows_no_session_says_that_stop_again"
)

cargo test --locked -p ade-core --features sandbox --lib --no-run || exit 1

run() {
  for round in 1 2 3 4 5; do
    cargo test --locked -q -p ade-core --features sandbox --lib -- \
      --exact --test-threads=1 --nocapture "${cases[@]}" > "run-$1-$round.log" 2>&1
    echo "=== $1, round $round, exit $?"
    grep -a "^test result" "run-$1-$round.log"
    grep -a "^    ipc::" "run-$1-$round.log"
  done
}

run with-line
export ADE_PROBE_NO_LINE=1
run without-line
