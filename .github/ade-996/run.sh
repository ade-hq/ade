#!/usr/bin/env bash
# Runs each case by name and prints its whole output. The job fails when a case did not run, when one
# that must pass fell in any round, and when one that must fall passed in any round.
set -uo pipefail
own=$(cd "$(dirname "$0")" && pwd)
mkdir -p logs
module=ipc::control::tests::account_plan::dispatch_wake
missing=0
wrong=0
must=pass
# A fall counts only with this text in the case's log: another cause is no proof.
by=
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > logs/build.log 2>&1 || {
  grep -aA14 '^error' logs/build.log | sed -n 1,160p
  exit 1
}
if [ "${1:-}" = suites ]; then
  cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
    -- accounts:: store:: usage:: agents:: account_plan:: > logs/suites.log 2>&1
  code=$?
  if [ "${RUNNER_OS:-}" = Windows ]; then
    # A case that returns at once on Windows counts as not run, whatever the harness prints.
    sed -nE 's/^test .*::([a-z0-9_]+) \.\.\. ok$/\1/p' logs/suites.log | sort -u > logs/passed.txt
    tr -d '\r' < "$own/windows-returns.txt" | sort -u | comm -12 - logs/passed.txt > logs/not-run.txt
    echo "NOT RUN ON WINDOWS: $(wc -l < logs/not-run.txt) of the cases printed as passed return at once here:"
    cat logs/not-run.txt
  fi
  grep -aE 'panicked at|^test .*FAILED|^test result|^failures:|^    [a-z_:]+$' logs/suites.log || true
  exit "$code"
fi
# The one of the eleven scenes that stands in another test program.
if [ "${1:-}" = scene-window ]; then
  name=role_tabs::window_close::a_full_reading_without_a_reset_blocks_resume_only_while_fresh
  code=0
  for round in 1 2 3 4 5; do
    log=logs/window-$round.log
    cargo test --locked -p ade-core --features test-loopback,sandbox --test claude_adapter -- "$name" --exact --show-output > "$log" 2>&1 || code=1
    grep -aq '^running 1 test' "$log" || { echo "NOT RUN: $name"; tail -n 40 "$log"; code=1; }
    grep -aE -A3 '^test |panicked at' "$log" || true
  done
  exit "$code"
fi
# Clients whose limits nobody reads, as Qwen Code and Claude Code on another sign-in.
if [[ ${1:-} =~ ^(reader|without-reader|without-ended|without-turn|first-form)$ ]]; then
  code=0
  one() { # <must> <round> <name> <cargo test's own words>
    local must=$1 log="logs/${3##*::}-$2.log" name=$3 fell=no
    shift 3
    cargo test --locked -p ade-core --features test-loopback,sandbox "$@" -- "$name" --exact --show-output > "$log" 2>&1 || fell=yes
    grep -aq '^running 1 test' "$log" || { echo "NOT RUN: $name"; tail -n 40 "$log"; code=1; }
    grep -aE -A2 '^ADE1105|^test |panicked at' "$log" | cut -c1-1500 || true
    if [ "$must" = fall ]; then
      grep -aA2 'panicked at' "$log" | grep -aqE -- "$text" && fell=named
      [ "$fell" = named ]
    else
      [ "$fell" = no ]
    fi || { echo "::error::$name must $must"; code=1; }
    echo "RESULT ${name##*::}: fell $fell, must $must"
  }
  # A fall counts only with this text.
  text='started without a question'
  qwen=role_tabs::qwen::move_by_hand::press_after_stop
  agy=ipc::control::tests::account_plan::standing::stopped_work::own_stops::command::antigravity::ended_stop
  last=store::claude::tests::a_stop_goes_by_the_last_turn_of_a_client_that_names_only_its_end
  for round in 1 2 3; do
    case $1 in
      without-turn)
        # One yes, whose agent had no turn, lets the next press through.
        one fall "$round" "$qwen::a_press_after_a_yes_and_no_turn_asks_again" --test claude_adapter
        one fall "$round" "$module::stop_after_question::a_press_on_claude_after_a_yes_asks_again_until_that_agent_has_had_a_turn" --lib
        one pass "$round" "$qwen::a_press_after_a_letter_was_worked_on_asks_nobody" --test claude_adapter
        ;;
      first-form)
        text='had a good turn since'
        one fall "$round" "$last" --lib
        ;;
      without-reader)
        # On Windows nobody can ask Claude Code at all, and that has a mend of its own.
        lib=fall
        [ "${RUNNER_OS:-}" = Windows ] && lib=pass
        one $lib "$round" "$module::stop_after_question::a_press_on_claude_whose_sign_in_gives_no_limits_does_not_go_by_room_from_before_the_stop" --lib
        one fall "$round" "$qwen::a_press_after_a_402_puts_the_question_where_work_may_cost_money" --test claude_adapter
        one pass "$round" "$qwen::a_press_after_a_402_starts_where_work_is_known_to_cost_nothing" --test claude_adapter
        ;;
      *)
        own=pass
        [ "$1" = without-ended ] && own=fall
        one pass "$round" "$module::stop_after_question::a_press_on_claude_whose_sign_in_gives_no_limits_does_not_go_by_room_from_before_the_stop" --lib
        one pass "$round" "$module::stop_after_question::a_press_on_claude_after_a_yes_and_a_good_turn_of_that_agent_asks_nobody" --lib
        one pass "$round" "$qwen::a_press_after_a_402_puts_the_question_where_work_may_cost_money" --test claude_adapter
        one pass "$round" "$qwen::a_press_after_a_402_starts_where_work_is_known_to_cost_nothing" --test claude_adapter
        text='started without a question'
        one $own "$round" "$qwen::a_press_after_a_402_asks_also_once_the_stopped_agent_has_ended" --test claude_adapter
        text='a fair yes was refused'
        for name in a_press_after_a_yes_and_a_good_turn_of_that_agent_asks_nobody \
          a_press_after_a_yes_and_a_new_402_asks_again \
          a_press_after_a_good_turn_asks_nobody_also_once_that_agent_has_ended \
          a_press_after_a_yes_and_no_turn_asks_again \
          a_press_after_a_letter_was_worked_on_asks_nobody \
          a_letter_goes_with_the_yes_and_waits_for_no_limit_after_it; do
          one $own "$round" "$qwen::$name" --test claude_adapter
        done
        one pass "$round" "$module::stop_after_question::a_press_on_claude_after_a_yes_asks_again_until_that_agent_has_had_a_turn" --lib
        # The living agent is ended by the start itself, so its yes is refused at the last check.
        text='a fair yes was refused.*unknown_limit_offer_changed|the stop went with its agent'
        one $own "$round" "$agy::a_press_after_an_antigravity_stop_asks_also_once_the_agent_has_ended" --lib
        text='failed: QwenCode$'
        one $own "$round" "$last" --lib
        ;;
    esac
  done
  exit "$code"
fi
# The cases whose helpers waited for a lock that they held, and every case beside them.
if [ "${1:-}" = locked ]; then
  code=0
  timeout 1500 cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
    -- account_plan::kept_reserve:: account_plan::room_wakes:: > logs/locked.log 2>&1 || code=1
  grep -aE '^test |panicked at|stays locked|has been running' logs/locked.log || true
  grep -aqE '^running [1-9]' logs/locked.log || code=1
  exit "$code"
fi
# Tells who starts; the arm refuses nobody, so the cases that expect a question fall here.
if [[ ${1:-} == starts-* ]]; then
  export ADE1105_STARTS=$PWD/logs/starts.txt
  : > "$ADE1105_STARTS"
  if [ "${RUNNER_OS:-}" = Windows ]; then
    ADE1105_STARTS=$(cygpath -w "$ADE1105_STARTS")
  fi
  case $1 in
    starts-standing) set -- account_plan::standing:: ;;
    starts-plan) set -- account_plan:: --skip account_plan::standing:: ;;
    starts-rest) set -- --skip account_plan:: ;;
  esac
  cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib -- "$@" > logs/starts.log 2>&1
  grep -aE '^test .*FAILED|^test result' logs/starts.log || true
  python3 "$own/starts.py" logs/starts.txt || python "$own/starts.py" logs/starts.txt
  exit
fi
rounds() {
  local name=$1 times=$2 short=${1##*::} fell=0 named=0 round log
  if [ "${RUNNER_OS:-}" = Windows ] && tr -d '\r' < "$own/windows-returns.txt" | grep -qx "$short"; then
    echo "NOT RUN ON WINDOWS: $short returns at once here"
    return
  fi
  for round in $(seq "$times"); do
    log="logs/$short-$round.log"
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
      -- "$module::$name" --exact --show-output > "$log" 2>&1 || {
        fell=$((fell + 1))
        grep -aA2 'panicked at' "$log" | grep -aqE -- "$by" && named=$((named + 1))
      }
    grep -aqE '^test result: .* [01] passed; [01] failed; .* filtered out' "$log" && grep -aq '^running 1 test' "$log" || {
      echo "NOT RUN: $name"; missing=1; tail -n 40 "$log"
    }
    echo "##### $short, round $round of $times"
    { grep -aE '^ADE996|^ADE1105|^test |panicked at|^assertion|^Codex must|^the late answer|^the 100 percent|^one press|^a failed question|^nobody asks|^a later stop|^dated|^started|^nothing starts|^no question|^asked|^the question gives|^nobody named|^the press asks|^the stale|^a known|^ +(left|right):|^waiting for|^called |^the core asks' "$log" || true; } | awk '!seen[$0]++' | cut -c1-2600
  done
  echo "RESULT $short: fell $fell of $times, $named by /$by/, must $must"
  case $must in
    pass) [ "$fell" -eq 0 ] ;;
    fall) [ "$named" -eq "$times" ] ;;
    either) true ;;
  esac || { echo "::error::$short fell $fell of $times and must $must"; wrong=1; }
}
unasked=a_press_on_claude_that_nobody_can_ask_puts_the_question_where_it_may_cost_money
plain=codex_keeps_its_unread_task_at_its_own_limit_on_resume
late=late_press failed=failed_read
stop=(
  a_press_after_the_stop_asks_and_codex_says_used_up
  a_press_after_the_stop_asks_once_and_starts_at_once_with_room
  room_asked_for_after_the_stop_starts_at_once_without_another_question
  a_press_after_the_stop_asks_the_person_when_the_question_fails
  a_press_after_the_stop_asks_the_person_when_codex_is_silent
  a_second_press_while_codex_is_asked_starts_nothing_and_asks_no_second_time
  a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer
  room_from_before_a_stop_with_a_named_reset_lets_no_press_through
  a_start_that_no_person_pressed_keeps_its_gates_after_the_stop
  a_yes_ends_with_another_reset_or_other_numbers_at_the_same_stop
  a_yes_starts_once_at_a_stop_with_a_named_reset
  a_press_after_a_stop_is_not_told_that_the_stopped_one_is_under_way
)
plan=(
  an_answer_without_proof_of_room_does_not_end_the_stop_of_a_stopped_agent
  a_plan_with_the_stopped_account_alone_asks_it_once_and_starts_with_room
  a_plan_with_the_stopped_account_alone_starts_nothing_once_it_is_used_up
  a_plan_with_the_stopped_account_alone_asks_the_person_when_the_question_fails
  a_plan_with_the_stopped_account_alone_asks_the_person_when_codex_is_silent
  a_plan_goes_on_to_its_second_account_when_the_stopped_one_shows_no_room
)
all() {
  local times=$1 name
  shift
  for name in "$@"; do rounds "$name" "$times"; done
}
case ${1:?} in
  plain) all 25 $plain ;;
  who) all 50 $plain ;;
  order)
    for order in write-inside write-inside-with-the-lock write-after; do
      export ADE996_ORDER=$order
      echo "##### ORDER $order"
      must=pass
      [ "$order" = write-inside ] && must=fall
      all 5 $plain
    done
    ;;
  dated)
    all 10 \
      $late::a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume \
      $late::a_late_answer_without_numbers_does_not_open_a_used_up_codex_account_to_a_resume \
      $failed::a_question_without_a_network_does_not_open_a_used_up_codex_account_to_a_resume \
      $failed::a_silent_codex_does_not_open_a_used_up_account_to_a_resume \
      $failed::a_failed_question_does_not_open_an_account_used_up_ten_minutes_ago_to_a_resume \
      $late::room_after_the_used_up_window_of_the_same_instant_does_not_open_codex \
      $late::no_numbers_after_the_used_up_window_of_the_same_instant_do_not_open_codex \
      $late::room_before_the_used_up_window_of_the_same_instant_does_not_open_codex \
      $late::no_numbers_before_the_used_up_window_of_the_same_instant_do_not_open_codex \
      $failed::a_good_answer_after_a_failed_question_opens_the_account_to_a_resume \
      $failed::a_good_codex_answer_after_a_failed_question_replaces_the_used_up_window \
      $failed::a_failed_codex_question_takes_away_a_reading_that_holds_nothing \
      $failed::a_failed_codex_question_holds_the_next_one_back_for_a_minute \
      $failed::an_account_used_up_without_a_reset_is_asked_about_at_any_age \
      $failed::a_good_answer_at_the_press_opens_an_account_used_up_without_a_reset
    module=accounts::limits::qwen_tests
    all 10 an_answer_whose_question_overlaps_leaves_a_used_up_window_that_still_holds
    ;;
  own)
    all 10 \
      codex_resume_at_its_limit_with_a_late_account_answer \
      codex_keeps_mail_unread_at_an_undated_stop_until_a_new_answer_shows_room \
      a_manual_codex_resume_starts_without_mail_if_the_reply_is_full \
      a_manual_codex_resume_keeps_mail_held_on_a_stale_reached_reply \
      codex_does_not_hold_mail_after_a_later_successful_turn \
      an_unconfirmed_resume_stays_visible_while_an_undated_limit_holds
    module=ipc::control::tests::account_plan::standing::undated_stop
    all 10 \
      resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff \
      a_worker_resumed_beside_a_waiting_one_is_told_that_adehq_keeps_checking
    module=ipc::control::tests::account_plan::choice
    all 10 \
      an_old_undated_qwen_limit_uses_the_persons_charge_terms \
      an_old_undated_unaskable_claude_limit_uses_the_persons_charge_terms
    ;;
  stops)
    # For the print alone: which stop the yes names and which one the store says.
    must=either
    all 2 \
      codex_keeps_mail_unread_at_an_undated_stop_until_a_new_answer_shows_room \
      a_manual_codex_resume_keeps_mail_held_on_a_stale_reached_reply \
      codex_does_not_hold_mail_after_a_later_successful_turn \
      an_unconfirmed_resume_stays_visible_while_an_undated_limit_holds \
      stop_after_question::a_press_after_the_stop_asks_the_person_when_the_question_fails
    module=ipc::control::tests::account_plan::standing::undated_stop
    all 2 \
      resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff \
      a_worker_resumed_beside_a_waiting_one_is_told_that_adehq_keeps_checking
    ;;
  beside)
    # What the mend of the second press must leave alone.
    module=ipc::control::tests::account_plan
    all 5 paid_sign_in::unpressed::downloads::a_start_in_the_terminal_beside_the_download_is_the_only_one \
      paid_sign_in::unpressed::downloads::a_stop_during_the_download_wins_over_the_restart \
      standing::undated_stop::stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff
    ;;
  times)
    # For the print alone: where the seconds of two presses go on the tree before the mend.
    must=either
    all 3 stop_after_question::a_second_press_while_codex_is_asked_starts_nothing_and_asks_no_second_time
    ;;
  helper)
    must=either
    all 2 stop_after_question::a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer
    ;;
  resets)
    # With a print: the reset of a stop before and after its agent has ended.
    all 2 \
      stop_after_question::a_yes_starts_once_at_a_stop_with_a_named_reset \
      stop_after_question::a_press_after_the_stop_asks_the_person_when_the_question_fails \
      stop_after_question::a_yes_ends_with_another_reset_or_other_numbers_at_the_same_stop
    ;;
  scenes)
    # Cases of main whose agents now start before the first stop, or whose account has room again.
    module=ipc::control::tests
    all 5 \
      account_plan::standing::a_role_that_goes_on_within_the_minute_does_not_stand \
      account_plan::standing::standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it \
      account_plan::standing::restart::a_reading_that_comes_during_a_request_of_the_duty_lets_its_next_one_through \
      account_plan::standing::restart::whatever_stands_in_the_way_at_the_role_holds_the_restart_back_alone \
      account_plan::standing::resumed::a_turn_that_the_client_begins_leaves_an_agent_where_its_person_stopped_it \
      account_plan::standing::resumed::the_plan_moves_an_agent_that_a_person_stopped_only_after_their_next_message \
      stop_reasons::a_notice_that_a_wait_took_comes_again_unless_a_whole_turn_followed \
      stop_reasons::of_two_reasons_that_hold_at_once_only_the_higher_one_is_told \
      stop_reasons::raised::a_dispatcher_whose_tab_waits_for_the_person_adds_a_row_and_no_second_notification
    ;;
  counted)
    # The question that the core puts for a standing agent after its stop counts for the next press.
    module=ipc::control::tests::account_plan::standing::beside
    all 3 questions_of_standing_agents_hold_a_start_back_for_one_interval
    all 3 a_standing_agent_asks_at_its_own_time_after_a_start_that_got_no_answer
    ;;
  restart)
    # Nobody can be asked and charges are not ruled out, after adehq has started again.
    module=ipc::control::tests::account_plan::paid_sign_in::unpressed::by_task::unknown_charges
    all 3 a_restart_brings_nobody_back_and_a_press_with_the_shown_terms_starts_one \
      unknown_charges_keep_recovery_from_starting_after_a_reboot
    ;;
  restarts)
    # Money that nobody knows, and money that is on, after adehq has started again.
    module=ipc::control::tests::account_plan::standing
    all 3 charge_recovery::silent_charge_read_retries_once_for_two_recoveries_after_a_restart \
      extra_usage::claude_on_in_the_full_reply_refuses_a_return_after_restart_and_notifies_once
    ;;
  proof)
    all 10 stop_after_question::an_answer_without_proof_of_room_does_not_end_the_stop_of_a_stopped_agent \
      stop_after_question::a_stop_ends_with_the_reset_that_a_later_answer_named
    ;;
  question)
    all 10 stop_after_question::$unasked
    ;;
  stop | plan | without-press | without-plan | without-yes | without-second | without-question)
    module+=::stop_after_question
    case $1 in
      stop) all 10 "${stop[@]}" ;;
      plan) all 10 "${plan[@]}" ;;
      without-press)
        # Two guards hold what must not change, with the mends and without them.
        for name in "${stop[@]}" "${plan[@]}"; do
          case $name in
            room_asked_for_after_the_stop_starts_at_once_without_another_question | \
              a_start_that_no_person_pressed_keeps_its_gates_after_the_stop) must=pass ;;
            # Nobody is asked there, so these two wait for the question in vain.
            a_second_press_while_codex_is_asked_starts_nothing_and_asks_no_second_time | \
              a_press_after_a_stop_is_not_told_that_the_stopped_one_is_under_way)
              must=fall by='waiting for Codex is asked'
              ;;
            a_press_after_the_stop_asks_once_and_starts_at_once_with_room | \
              a_plan_with_the_stopped_account_alone_asks_it_once_and_starts_with_room | \
              a_plan_with_the_stopped_account_alone_starts_nothing_once_it_is_used_up | \
              a_plan_goes_on_to_its_second_account_when_the_stopped_one_shows_no_room)
              must=fall by='failed: (Resume|Named|Unnamed)$'
              ;;
            *) must=fall by='started without a question' ;;
          esac
          rounds "$name" 3
        done
        ;;
      without-yes)
        must=fall by='"admitted":true,.*unknown_limit_offer_changed'
        all 3 \
          a_press_after_the_stop_asks_the_person_when_the_question_fails \
          a_press_after_the_stop_asks_the_person_when_codex_is_silent \
          a_yes_ends_with_another_reset_or_other_numbers_at_the_same_stop \
          a_plan_with_the_stopped_account_alone_asks_the_person_when_the_question_fails \
          a_plan_with_the_stopped_account_alone_asks_the_person_when_codex_is_silent
        all 3 a_yes_starts_once_at_a_stop_with_a_named_reset
        must=pass
        all 3 a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer
        ;;
      without-second)
        must=fall by='the second press is answered at once'
        all 3 a_second_press_while_codex_is_asked_starts_nothing_and_asks_no_second_time
        must=pass
        all 3 a_press_after_a_stop_is_not_told_that_the_stopped_one_is_under_way
        ;;
      without-question)
        must=fall by='started without a question'
        all 3 "$unasked"
        ;;
      without-plan)
        must=fall by='started without a question|failed: Unnamed$'
        all 3 "${plan[@]}"
        ;;
    esac
    ;;
  *) echo "no such list: $1" >&2; exit 2 ;;
esac
exit $((missing || wrong))
