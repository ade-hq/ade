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
# The whole core and the letter's case build what they need by themselves.
[[ ${1:-} == core-* || ${1:-} == letter ]] || cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run > logs/build.log 2>&1 || {
  grep -aA14 '^error' logs/build.log | sed -n 1,160p
  exit 1
}
# The unit cases of the store and of the accounts, the limits among them, five rounds.
if [[ ${1:-} =~ ^(store|accounts)$ && -z ${ADE1105_SUITE:-} ]]; then
  code=0
  for round in 1 2 3 4 5; do
    echo "##### $1, round $round of 5"
    ADE1105_SUITE=$round bash "$0" "$1" || { echo "::error::$1 fell in round $round"; code=1; }
    mv logs/suites.log "logs/suites-$round.log"
  done
  exit "$code"
fi
if [[ ${1:-} =~ ^(suites|store|accounts|agents|plans|plans-standing|programs|adapter|beside)$ ]]; then
  every=ipc::control::tests::account_plan::
  what=(--lib) filters=("$1::")
  case $1 in
    suites) filters=(accounts:: store:: usage:: agents:: account_plan::) ;;
    plans) filters=("$every" --skip "${every}standing::") ;;
    plans-standing) filters=("${every}standing::") ;;
    adapter) what=(--test claude_adapter) filters=() ;;
    beside) filters=(supervisor:: pty:: ipc::control::tests::waits::) ;;
    programs)
      what=(--test qwen_adapter --test store_control --test store_creations
        --test store_database --test store_handovers --test store_records --test store_tasks)
      filters=()
      ;;
  esac
  cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox "${what[@]}" \
    -- "${filters[@]}" > logs/suites.log 2>&1
  code=$?
  if [ "$1" = programs ]; then
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox \
      --test claude_adapter -- role_tabs::qwen:: >> logs/suites.log 2>&1 || code=1
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox \
      --test conformance -- accounts_registry:: >> logs/suites.log 2>&1 || code=1
  fi
  if [[ $1 =~ ^(programs|adapter)$ ]]; then
    if [ "${RUNNER_OS:-}" = Windows ]; then
      # Main keeps a list of what falls there. Only another fall, or a program without an end, is red.
      tr -d '\r' < logs/suites.log | sed -nE 's/^test (.*) \.\.\. FAILED$/\1/p' | sort -u > logs/fell.txt
      tr -d '\r' < scripts/ci/windows/known-failures.txt | sed -n 's/^ade-core --test [a-z_]*: //p' | sort -u > logs/known.txt
      echo "KNOWN ON WINDOWS, from main's list:"
      comm -12 logs/fell.txt logs/known.txt
      code=0
      comm -23 logs/fell.txt logs/known.txt | sed 's/^/::error::new fall: /' | grep . && code=1
      [ "$(grep -acE '^ +Running ' logs/suites.log)" = "$(grep -ac '^test result' logs/suites.log)" ] || {
        echo '::error::a program has no end'
        code=1
      }
    fi
  fi
  tr -d '\r' < logs/suites.log | grep -acE '^test .* \.\.\. ok$' | sed 's/^/CASES PASSED: /'
  # Counted to the end: a grep that leaves early breaks the pipe, and pipefail calls that a fault.
  ran=$(tr -d '\r' < logs/suites.log | grep -acE '^running [1-9]')
  [ "$ran" -gt 0 ] || { echo '::error::no case ran'; code=1; }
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
# The first job of the big run: the letter's case alone, both ways to its end. Nothing big starts
# before it passed.
if [ "${1:-}" = letter ]; then
  name=role_tabs::qwen::move_by_hand::press_after_stop::a_letter_goes_with_the_yes_and_waits_for_no_limit_after_it
  code=0
  for round in 1 2 3; do
    log=logs/letter-$round.log
    cargo test --locked -p ade-core --features test-loopback,sandbox --test claude_adapter -- "$name" --exact --show-output > "$log" 2>&1 || code=1
    grep -aq '^running 1 test' "$log" || { echo "NOT RUN: $name"; tail -n 60 "$log"; code=1; }
    grep -aE -A3 '^ADE1105|^test |panicked at' "$log" | cut -c1-1500 || true
    for ended in false true; do
      if grep -aq "^ADE1105 the letter's case is through, ended $ended" "$log"; then
        echo "RESULT round $round, ended $ended: through"
      else
        echo "::error::round $round, ended $ended: not reached"
        code=1
      fi
    done
  done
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
# Tells who starts; the arm refuses nobody, so the cases that expect a question fall here. One part
# of all the library's cases: starts-<part>-of-<parts>. Red when a case did not end, and when a start
# that no person pressed would be asked.
if [[ ${1:-} =~ ^starts-([0-9]+)-of-([0-9]+)$ ]]; then
  part=${BASH_REMATCH[1]} parts=${BASH_REMATCH[2]}
  export ADE1105_STARTS=$PWD/logs/starts.txt
  : > "$ADE1105_STARTS"
  if [ "${RUNNER_OS:-}" = Windows ]; then
    ADE1105_STARTS=$(cygpath -w "$ADE1105_STARTS")
  fi
  core=(cargo test --locked -p ade-core --no-fail-fast --features "test-loopback,sandbox" --lib --)
  "${core[@]}" --list --format terse 2> logs/list.log | tr -d '\r' | sed -n 's/: test$//p' | sort > logs/all.txt
  awk -v part="$part" -v parts="$parts" 'NR % parts == part % parts' logs/all.txt > logs/names.txt
  [ -s logs/names.txt ] || { echo "::error::no cases for part $part"; exit 1; }
  # Windows takes about 32000 letters in one command.
  xargs -s 24000 timeout 700 "${core[@]}" --exact < logs/names.txt > logs/starts.log 2>&1 || true
  tr -d '\r' < logs/starts.log | sed -nE 's/^test (.*) \.\.\. (ok|FAILED|ignored.*)$/\1/p' | sed 's/ - should panic$//' | sort -u > logs/ended.txt
  code=0
  sort -u logs/names.txt | comm -23 - logs/ended.txt > logs/missing.txt
  echo "PART $part of $parts: $(wc -l < logs/names.txt) of $(wc -l < logs/all.txt) cases, without an end $(wc -l < logs/missing.txt)"
  if [ -s logs/missing.txt ]; then
    echo "::error::$(wc -l < logs/missing.txt) cases have no end"
    cat logs/missing.txt
    code=1
  fi
  grep -aE '^test .*FAILED|^test result|has been running' logs/starts.log || true
  python=python3
  command -v python3 > /dev/null || python=python
  "$python" "$own/starts.py" logs/starts.txt || code=1
  exit "$code"
fi
# Every target of the core. Red on any fall, and on Linux when one of the cases that need the locked
# Rulesync package did not run.
if [[ ${1:-} == core-* ]]; then
  standing=ipc::control::tests::account_plan::standing::
  case $1 in
    core-native) set -- --features sandbox ;;
    core-loopback) set -- --features test-loopback,sandbox ;;
    core-loopback-rest) set -- --features test-loopback,sandbox -- --skip "$standing" ;;
    core-loopback-standing) set -- --features test-loopback,sandbox --lib -- "$standing" ;;
    *) exit 2 ;;
  esac
  code=0
  cargo test --locked -p ade-core --no-fail-fast "$@" > logs/core.log 2>&1 || code=1
  tr -d '\r' < logs/core.log | grep -aE '^error|panicked at|^test .*FAILED|^test result:|has been running' || true
  tr -d '\r' < logs/core.log | sed -nE 's/^test (.*::)?([a-z0-9_]+) \.\.\. ok$/\2/p' | sort -u > logs/passed.txt
  if [ "${RUNNER_OS:-}" = Windows ]; then
    tr -d '\r' < "$own/windows-returns.txt" | sort -u | comm -12 - logs/passed.txt > logs/not-run.txt
    echo "NOT RUN ON WINDOWS: $(wc -l < logs/not-run.txt) of the cases printed as passed return at once here:"
    cat logs/not-run.txt
  elif [ "$(wc -l < logs/passed.txt)" -gt 0 ] && [[ $* != *--lib* ]]; then
    sort -u "$own/rulesync-cases.txt" | comm -23 - logs/passed.txt > logs/rulesync-missing.txt
    echo "RULESYNC: $(wc -l < "$own/rulesync-cases.txt") cases, not passed $(wc -l < logs/rulesync-missing.txt)"
    if [ -s logs/rulesync-missing.txt ]; then
      cat logs/rulesync-missing.txt
      code=1
    fi
  fi
  exit "$code"
fi
target=(--lib)
rounds() {
  local name=$1 times=$2 short=${1##*::} fell=0 named=0 round log
  if [ "${RUNNER_OS:-}" = Windows ] && tr -d '\r' < "$own/windows-returns.txt" | grep -qx "$short"; then
    echo "NOT RUN ON WINDOWS: $short returns at once here"
    return
  fi
  for round in $(seq "$times"); do
    log="logs/$short${ADE1105_SCENE:+-scene-$ADE1105_SCENE}-$round.log"
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox "${target[@]}" \
      -- "$module::$name" --exact --show-output > "$log" 2>&1 || {
        fell=$((fell + 1))
        grep -aA2 'panicked at' "$log" | grep -aqE -- "$by" && named=$((named + 1))
      }
    grep -aqE '^test result: .* [01] passed; [01] failed; .* filtered out' "$log" && grep -aq '^running 1 test' "$log" || {
      echo "NOT RUN: $name"; missing=1; tail -n 40 "$log"
    }
    echo "##### $short${ADE1105_SCENE:+, scene $ADE1105_SCENE}, round $round of $times"
    { grep -aE '^ADE996|^ADE1105|^test |panicked at|^assertion|^Codex must|^the late answer|^the 100 percent|^one press|^a failed question|^nobody asks|^a later stop|^dated|^started|^nothing starts|^no question|^asked|^the question gives|^nobody named|^the press asks|^the stale|^a known|^ +(left|right):|^waiting for|^called |^the core asks' "$log" || true; } | awk '!seen[$0]++' | cut -c1-2600
  done
  echo "RESULT $short${ADE1105_SCENE:+, scene $ADE1105_SCENE}: fell $fell of $times, $named by /$by/, must $must"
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
# The two cases of the order in which answers about the limits come. Each red arm fells its own one.
ahead() {
  module=store::claude::tests
  all "$1" a_used_up_window_ahead_of_the_clock_gives_way_only_to_a_later_question
}
order() {
  module=accounts::limits::qwen_tests
  all "$1" a_used_up_window_stays_against_an_overlapping_question_in_either_order
}
# The points of the first outside round: the stop behind an agent at work, its age, and an answer to
# a question from before the stop.
work() {
  module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question::at_work
  all "$1" a_press_on_codex_asks_while_the_agent_of_the_yes_is_at_work \
    a_press_on_claude_asks_while_the_agent_of_the_yes_is_at_work
}
kept() {
  module=store::claude::tests
  all "$1" a_stop_stands_until_a_later_turn_of_its_agent_has_ended_well
}
aged() {
  module=store::claude::tests
  all "$1" a_stop_without_a_reset_counts_for_the_longest_window_of_its_client
}
# The agent goes on in its stopped tab itself, without a new start.
tab() {
  module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question::at_work
  all "$1" "${@:2}"
}
in_codex=a_press_asks_while_codex_goes_on_in_its_stopped_tab
in_claude=a_press_asks_while_claude_goes_on_in_its_stopped_tab
stored() {
  module=store::claude::tests
  all "$1" "${@:2}"
}
left=a_stop_that_its_agent_has_left_stands_until_a_good_turn_after_it
back=a_turn_on_another_account_leaves_a_stop_where_it_was
second=a_session_in_a_second_tab_has_its_own_stop_and_ends_the_first_one
# What a client reports as it goes on from its limit.
client() {
  module=agents::turn_end::tests
  all "$1" "${@:2}"
}
ways=every_way_on_from_a_limit_keeps_the_stop_and_its_reset
carried=a_codex_that_goes_on_from_an_earlier_generations_stop_keeps_none_of_its_own
opencode() {
  module=agents::opencode::monitor::tests
  all "$1" opencode_that_goes_on_from_its_limit_keeps_the_stop
}
# A recovery that finds a stop without a reset.
recovery() {
  target=(--test claude_adapter) module=role_tabs::role_recovery
  all "$1" "${@:2}"
  target=(--lib)
}
once=a_role_brought_back_after_a_limit_is_told_once_to_go_on
at_once=a_stop_without_a_reset_is_asked_about_at_once
no_room=an_answer_without_room_after_a_stop_starts_nothing_and_is_not_asked_for_again_at_once
late_yes=ipc::control::tests::account_plan::dispatch_wake::stop_after_question::late_yes
of_claude=a_late_yes_to_a_resume_of_claude_gets_a_new_question
of_dialogue=a_late_yes_to_enable_the_dialogue_gets_a_new_question
two=of_two_used_up_windows_the_later_question_stays_in_either_order
# One line of the head is off.
off() {
  export ADE1105_OFF=$1
  echo "##### OFF ${1:-nothing}"
}
# <row> <the words of its fall, or nothing where it must pass>
way() {
  export ADE1105_ROW=$1
  must=pass by=
  [ -z "${2:-}" ] || must=fall by=$2
  echo "ROW $1 with ${ADE1105_OFF:-nothing} off"
  client 1 $ways
  export ADE1105_ROW=
}
case ${1:?} in
  recovery)
    recovery 5 $once $at_once $no_room
    ;;
  old-yes)
    module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question
    all 5 "$unasked" \
      a_press_after_the_stop_asks_the_person_when_the_question_fails \
      a_press_after_the_stop_asks_the_person_when_codex_is_silent \
      a_yes_starts_once_at_a_stop_with_a_named_reset \
      a_plan_with_the_stopped_account_alone_asks_the_person_when_the_question_fails \
      a_plan_with_the_stopped_account_alone_asks_the_person_when_codex_is_silent \
      a_yes_holds_for_its_own_stop_and_ends_with_a_newer_answer \
      a_yes_ends_with_another_reset_or_other_numbers_at_the_same_stop
    ;;
  late-yes)
    # The question has expired. The page's own fields, a resume first.
    module=$late_yes
    all 5 a_late_yes_to_a_resume_gets_a_new_question \
      a_late_yes_to_a_resume_in_a_plan_gets_a_new_question \
      a_late_yes_to_a_resume_on_the_chosen_account_gets_a_new_question \
      a_late_yes_to_a_resume_beside_a_choice_of_another_client_gets_a_new_question \
      $of_claude $of_dialogue \
      a_late_yes_to_a_new_session_gets_a_new_question \
      a_late_yes_to_a_start_gets_a_new_question \
      a_yes_to_a_resume_ends_when_the_person_chooses_another_account
    ;;
  units)
    # Two used-up windows, the rows beside them, and what `/clear` leaves.
    ahead 5
    order 5
    all 5 $two an_answer_whose_question_overlaps_leaves_a_used_up_window_that_still_holds
    client 5 $ways
    ;;
  arms)
    # The tree with its switches and nothing off: each case passes.
    off ''
    module=accounts::limits::qwen_tests
    all 1 $two
    module=$late_yes
    all 1 $of_claude $of_dialogue
    module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question
    all 1 "$unasked"
    recovery 1 $at_once $no_room
    must=fall
    off two
    module=accounts::limits::qwen_tests
    by='the earlier question replaced the later one'
    all 3 $two
    module=$late_yes
    off none
    by='the yes launched nothing'
    all 3 $of_claude $of_dialogue
    off twice
    by='one yes starts once'
    all 3 $of_claude $of_dialogue
    module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question
    off name
    by='left: String\("another"\)'
    all 3 "$unasked"
    off account
    all 3 "$unasked"
    off next
    by='left: String\("the next one"\)'
    all 3 "$unasked"
    off ask
    by='asked after the stop, power loss'
    recovery 3 $at_once
    off again
    by='asked again after the edit'
    recovery 3 $no_room
    ;;
  controls)
    asks='started without a question'
    codex=a_press_on_codex_asks_while_the_agent_of_the_yes_is_at_work
    at_work=ipc::control::tests::account_plan::dispatch_wake::stop_after_question::at_work
    # Nothing is off: every way on keeps the stop and its exact reset.
    off ''
    client 1 $ways
    # Two places keep the stop. Without both, each way on falls by itself.
    off clear,state
    for row in ClaudeCode:UserPromptSubmit ClaudeCode:PermissionRequest ClaudeCode:Notification \
      ClaudeCode:SessionStart QwenCode:UserPromptSubmit QwenCode:PermissionRequest \
      Antigravity:PreInvocation Antigravity:statusline ClaudeCode:clear Codex:task_started; do
      way $row 'lost the stop'
    done
    # The first place takes the reset along before the client's limit is cleared.
    off clear
    for row in ClaudeCode:Notification ClaudeCode:SessionStart QwenCode:UserPromptSubmit \
      Antigravity:PreInvocation Antigravity:statusline ClaudeCode:clear; do
      way $row 'lost the stop'
    done
    # These two keep the stop itself, and it comes back after a good turn once the session is lost.
    way ClaudeCode:UserPromptSubmit 'ClaudeCode: UserPromptSubmit$'
    way ClaudeCode:PermissionRequest 'ClaudeCode: PermissionRequest$'
    way QwenCode:PermissionRequest
    way Codex:task_started
    # The second place serves the ways that clear nothing.
    off state
    for row in ClaudeCode:UserPromptSubmit ClaudeCode:PermissionRequest QwenCode:PermissionRequest \
      Codex:task_started; do
      way $row 'lost the stop'
    done
    for row in ClaudeCode:Notification ClaudeCode:SessionStart QwenCode:UserPromptSubmit \
      Antigravity:PreInvocation Antigravity:statusline ClaudeCode:clear; do
      way $row
    done
    # The other lines, each with the case that falls by it alone.
    must=fall
    off forget
    by='it took an earlier stop for its own'
    client 3 $carried
    off opencode
    by='OpenCode lost the stop'
    opencode 3
    off reset
    by='stands past its reset'
    stored 3 $left
    off newest
    by='lost its named reset'
    stored 3 $left
    off turn
    by='a fair yes was refused.*unknown_limit_offer_changed'
    tab 3 $in_codex
    off other
    by='came back, Running'
    stored 3 $back
    off tabs
    by='stopped in the second tab'
    stored 3 $second
    # A Codex that was started by a yes carries the stop itself, so either line holds it.
    module=$at_work must=pass by=
    off cut
    all 3 $codex
    off carry
    all 3 $codex
    must=fall by=$asks
    off cut,carry
    all 3 $codex
    # Without a carried stop the first line alone holds it for Codex too.
    off cut
    export ADE1105_ROW=Codex by='the turn ended'
    kept 3
    export ADE1105_ROW=
    ;;
  answers) ahead 10; order 10 ;;
  points)
    work 10
    tab 10 $in_codex $in_claude
    kept 10
    stored 10 $left $back $second
    client 10 $ways $carried
    opencode 10
    aged 10
    module=ipc::control::tests::account_plan::dispatch_wake::stop_after_question
    all 10 an_answer_to_a_question_from_before_the_stop_lets_no_press_through
    ;;
  without-skip | without-cut)
    aged 3
    must=fall by='started without a question'
    work 3
    by='the turn ended'
    kept 3
    ;;
  without-age | without-window)
    kept 3
    work 3
    must=fall by='came back late'
    [ "$1" = without-window ] && by='QwenCode stands there for'
    aged 3
    ;;
  without-left)
    work 3
    client 3 $ways
    must=fall by='started without a question'
    tab 3 $in_codex $in_claude
    by='left its stop'
    stored 3 $left
    ;;
  without-state)
    work 3
    stored 3 $left $back
    must=fall by='started without a question'
    tab 3 $in_codex $in_claude
    by='UserPromptSubmit lost the stop'
    client 3 $ways
    by='goes on in a second tab on one, a good turn Some'
    stored 3 $second
    ;;
  without-parts)
    # Lines that stand apart from one another, each with a case or a text of its own.
    work 3
    kept 3
    tab 3 $in_claude
    must=fall by='a fair yes was refused.*unknown_limit_offer_changed'
    tab 3 $in_codex
    by='Notification lost the stop'
    client 3 $ways
    by='it took an earlier stop for its own'
    client 3 $carried
    by='OpenCode lost the stop'
    opencode 3
    by='stands past its reset'
    stored 3 $left
    by='came back, Running'
    stored 3 $back
    by='stopped in the second tab'
    stored 3 $second
    ;;
  asked)
    # Read on Linux alone: on Windows the case returns at once.
    module=ipc::control::tests::account_plan::extra_usage::review
    all 10 a_stop_during_a_question_wins_over_its_refusal
    ;;
  without-ahead)
    order 3
    must=fall by='room from an earlier question took the place of the used-up window'
    ahead 3
    ;;
  without-order)
    ahead 3
    must=fall by='used up until .*, seen at [0-9]+, first false, then saved at'
    order 3
    ;;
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
