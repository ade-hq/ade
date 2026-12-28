#!/usr/bin/env bash
# run.sh <list>: runs each case of a list by name for some rounds and prints its lines.
# Red when a case did not run, when one that must pass fell, and when one that must fall did not fall
# by the text it names. A case that returns at once on Windows is told as NOT RUN and never as passed.
set -uo pipefail
list=${1:?a list}
mkdir -p logs
features=(--features "test-loopback,sandbox")
every=ipc::control::tests::account_plan::
stop=${every}dispatch_wake::stop_after_question::
itself=${stop}by_itself::
money=${itself}said_off::
beside=${every}standing::stop_beside::
agents=${every}paid_sign_in::unpressed::agents_relaunch::
notice=${every}window_close::after_reset::
words=notifications::tests::language::
wrong=0

suite() {
  local code=0
  timeout 4500 cargo test --locked -p ade-core --no-fail-fast "${features[@]}" "$@" > logs/suite.log 2>&1 || code=1
  tr -d '\r' < logs/suite.log | grep -aE '^error|panicked at|^test .*FAILED|^test result:|has been running|^ +(left|right):' || true
  grep -aqE '^test result: .* [1-9][0-9]* passed' logs/suite.log || { echo "::error::nothing passed"; code=1; }
  exit "$code"
}
case $list in
  rest) suite -- --skip "$every" ;;
  plans) suite --lib -- "$every" --skip "${every}standing::" ;;
  standing) suite --lib -- "${every}standing::" ;;
esac

if [[ $list == page || $list == old-page || $list == old-line ]]; then
  # The page's cases of the card. On the old products just the named ones fall.
  bun run test:ui restore-limit-unknown restore-after-reset waiting-letter --bail=0 --reporter=default --reporter=json \
    --outputFile.json="$PWD/logs/page.json" > logs/page.log 2>&1
  tail -60 logs/page.log
  node -e '
    const { testResults } = JSON.parse(require("fs").readFileSync("logs/page.json", "utf8"));
    const all = testResults.flatMap((file) => file.assertionResults);
    const fell = all.filter((one) => one.status !== "passed").map((one) => one.title).sort();
    const line = [
      "adehq starts an agent itself while its recovery waits, and not when a person has to act",
      "an agent that waits for a reset is started by the person after it",
      "the summary asks for a press only where adehq does not start the agent itself",
    ];
    const must = process.argv[1] === "page" ? [] : process.argv[1] === "old-line" ? line : [
      "a late first answer does not take the settled agents away",
      "a letter that waits for something else says nothing of a limit",
      "a whole summary costs no further read",
      "the page misses no agent that is settled before it has subscribed",
      "the page reads the summary again when the core has the rest of it, and no more after that",
    ];
    console.log(`RESULT ${process.argv[1]}: ${all.length} cases, fell:`, fell);
    if (all.length !== (process.argv[1] === "old-page" ? 13 : 16) || JSON.stringify(fell) !== JSON.stringify(must)) {
      console.log("::error::another list than expected:", must);
      process.exit(1);
    }' "$list"
  exit
fi

cargo test --locked -p ade-core "${features[@]}" --lib --no-run > logs/build.log 2>&1 || {
  grep -aA14 '^error' logs/build.log | sed -n 1,160p
  exit 1
}
names() { # <how many> <module> [what to leave out]
  local found
  found=$(cargo test --locked -p ade-core "${features[@]}" --lib -- "$2" ${3:+--skip "$3"} --list --format terse 2> /dev/null | tr -d '\r' | sed -n 's/: test$//p')
  if [[ $(grep -c . <<< "$found") != "$1" ]]; then
    echo "::error::$2 has another number of cases than $1" >&2
    return 1
  fi
  echo "$found"
}
# These return at once on Windows without a word, where nobody can ask Claude Code for its limits.
returns=(
  a_start_of_an_agent_at_an_unknown_limit_leaves_the_worker_as_it_is
  a_promotion_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is
  a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is
  without_a_plan_a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_too
)
one() { # <rounds> <pass|look|the text of the fall> <case> [the scene in which it falls]
  local times=$1 must=$2 name=$3 scene=${4:-} short=${3##*::} fell=0 named=0 ran=0 round log text
  if [[ ${RUNNER_OS:-} == Windows && " ${returns[*]} " == *" $short "* ]]; then
    echo "NOT RUN ON WINDOWS: $short"
    return
  fi
  for round in $(seq "$times"); do
    log=logs/$list-$short-${ADE1108_OFF:-as-it-is}-${ADE1108_FIRST:-ends}-$round.log
    text=$log.txt
    local code=0
    cargo test --locked -p ade-core "${features[@]}" --lib -- "$name" --exact --show-output > "$log" 2>&1 || code=1
    tr -d '\r' < "$log" > "$text"
    if grep -aqE 'NOT RUN on Windows|probing is unavailable on this platform' "$text"; then
      echo "NOT RUN ON WINDOWS: $short"
      [[ ${RUNNER_OS:-} == Windows ]] || { echo "::error::$short did not run"; wrong=1; }
      return
    fi
    if ((code)); then
      fell=$((fell + 1))
      if grep -aA3 'panicked at' "$text" | grep -aqE -- "$must" \
        && { [[ -z $scene ]] || grep -a '^ADE1108' "$text" | tail -1 | grep -aqF -- "$scene"; }; then
        named=$((named + 1))
      fi
    fi
    grep -aqx 'running 1 test' "$text" && ran=$((ran + 1))
    echo "##### $short ${ADE1108_OFF:-} ${ADE1108_FIRST:-}, round $round of $times"
    { grep -aE '^ADE1108|^test |panicked at|^assertion|^ +(left|right):|^the |^started|^one yes|^an agent|^a word|^an old' "$text" || true; } | awk '!seen[$0]++' | cut -c1-2000
  done
  echo "RESULT $list $short ${ADE1108_OFF:-} ${ADE1108_FIRST:-}: ran $ran of $times, fell $fell, $named by /$must/ ${scene:+in "$scene"}"
  if [[ $ran != "$times" ]] || { [[ $must == pass ]] && ((fell > 0)); } || { [[ $must != pass && $must != look ]] && ((named != times)); }; then
    echo "::error::$list $short ${ADE1108_OFF:-} ${ADE1108_FIRST:-}: ran $ran, fell $fell, by its text $named of $times, must: $must"
    wrong=1
  fi
}
each() { # <rounds> <what must be> <how many> <module> [what to leave out]
  local found name
  found=$(names "$3" "$4" "${5:-}") || { wrong=1; return; }
  while read -r name; do one "$1" "$2" "$name" < /dev/null; done <<< "$found"
}
once=(
  "${stop}a_yes_starts_once_at_a_stop_with_a_named_reset"
  "${stop}late_yes::a_late_yes_to_a_resume_gets_a_new_question"
  "${stop}by_agents::a_consent_to_paid_work_lets_an_agents_start_past_a_stop_on_claude"
)
case $list in
  agents)
    each 5 pass 5 "${stop}by_agents::"
    each 5 pass 11 "$agents"
    one 5 pass "${once[0]}"
    one 5 pass "${once[1]}"
    # The controls: a move still goes back, and a recovery at its reset still starts.
    one 5 pass "${every}who_chose::a_move_that_goes_back_is_told_until_the_next_launch"
    one 5 pass "${every}standing::stopped_work::own_stops::an_agent_that_recovery_brings_back_after_the_reset_is_told_as_one_that_goes_on"
    ;;
  letters)
    each 5 pass 11 "${stop}waiting_letter::"
    each 5 pass 9 "${stop}other_roads::"
    ;;
  opens)
    each 5 pass 13 "$itself" "$money"
    each 5 pass 4 "$beside"
    one 5 pass "${words}an_agent_whose_limit_is_unknown_is_not_counted_as_restored"
    each 5 pass 2 "$notice"
    one 5 pass "${words}each_restored_agent_has_a_line_with_what_became_of_it"
    ;;
  money)
    each 5 pass 9 "$money" "${money}reserve::"
    each 5 pass 4 "${money}reserve::"
    # The cases that came with the join: how far a start goes where Claude says that nothing is charged.
    each 5 pass 3 "${every}window_close::vendor_cutoff::"
    each 5 pass 2 "${every}room_wakes::vendor_cutoff::"
    each 5 pass 6 "${every}extra_usage::vendor_cutoff::"
    ;;
  old-agents)
    # The start goes through, or the old agent is gone.
    fall='started|the old agent is gone|left == right'
    for name in \
      by_agents::an_agent_sends_nobody_on_after_a_stop_until_codex_shows_room \
      by_agents::an_agent_sends_nobody_on_after_a_stop_on_a_claude_that_nobody_can_ask \
      by_agents::without_extra_charges_only_a_named_reset_holds_an_agents_start_on_claude; do
      one 3 "$fall" "$stop$name"
    done
    for name in \
      without_a_plan_a_used_up_limit_holds_a_start_of_an_agent_too \
      a_withdrawn_consent_lets_no_agents_start_past_a_used_up_limit \
      a_consent_with_nothing_to_pay_lets_no_agents_start_past_a_used_up_limit \
      a_promotion_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is \
      a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_as_it_is \
      without_a_plan_a_relaunch_that_learns_of_the_used_up_limit_leaves_the_worker_too; do
      one 3 "$fall" "$agents$name"
    done
    for name in \
      a_consent_to_paid_work_lets_an_agents_start_past_a_used_up_limit \
      a_start_of_an_agent_at_a_used_up_limit_leaves_the_worker_as_it_is \
      a_start_of_an_agent_at_an_unknown_limit_leaves_the_worker_as_it_is \
      in_a_plan_a_consent_lets_no_agents_start_past_a_used_up_limit \
      a_start_refused_after_the_stop_leaves_the_session_to_the_persons_press; do
      one 3 pass "$agents$name"
    done
    ;;
  old-press)
    for name in \
      a_letter_for_an_idle_agent_waits_until_codex_shows_room \
      a_waiting_letter_goes_in_once_its_own_question_shows_room \
      a_waiting_letter_names_the_reset_of_the_stop \
      a_letter_of_an_agent_waits_as_a_persons_does \
      a_persons_yes_takes_the_waiting_letter_along \
      a_letter_says_that_nobody_can_ask_the_account \
      a_yes_to_extra_charges_starts_the_agent_with_its_waiting_letter \
      a_waiting_letter_follows_an_agent_that_began_without_it; do
      one 3 'the letter is lost' "${stop}waiting_letter::$name"
    done
    one 3 'left == right' "${stop}waiting_letter::a_waiting_letter_asks_again_after_one_five_and_fifteen_minutes"
    one 3 'started on old room' "${stop}waiting_letter::a_letter_after_a_hand_in_waits_until_codex_shows_room"
    one 1 look "${stop}waiting_letter::a_consent_to_paid_work_lets_a_letter_after_a_hand_in_go"
    for name in a_past_session a_session_taken_to_the_stopped_account a_session_that_the_plan_takes_there \
      a_move_by_hand a_handover a_handover_by_the_plan; do
      one 3 'started on old room|taken on old room' "${stop}other_roads::${name}_passes_no_stop_on_old_room"
    done
    for name in a_session_goes_on_the_stopped_account_once_it_shows_room \
      a_move_by_hand_goes_to_the_stopped_account_once_it_shows_room \
      a_refusal_at_a_stop_with_a_named_reset_names_that_time; do
      one 1 look "${stop}other_roads::$name"
    done
    ;;
  old-itself)
    for name in \
      an_agents_start_asks_once_after_the_stop_and_goes_only_where_it_costs_nothing \
      an_agents_start_goes_by_what_codex_says_after_the_stop \
      a_window_brings_an_agent_back_once_its_account_shows_room_after_the_stop \
      a_window_leaves_an_agent_down_whose_account_is_used_up_after_the_stop \
      a_window_brings_an_agent_back_without_an_answer_where_it_costs_nothing \
      a_window_leaves_the_start_to_the_person_where_it_may_cost_money \
      a_window_asks_an_account_once_for_all_its_agents; do
      one 3 'started on old room' "$itself$name"
    done
    one 3 pass "${itself}a_road_that_tries_again_passes_no_stop_on_old_room"
    one 3 pass "${itself}a_window_brings_an_agent_back_without_a_question_where_nobody_has_stopped"
    each 3 'started on old room' 4 "$beside"
    ;;
  old-tab)
    one 3 'no such event of the tab' "${stop}waiting_letter::a_letter_says_that_nobody_can_ask_the_account"
    ;;
  old-restore)
    one 3 'the window waited for a silent account' "${itself}silent_accounts::two_silent_accounts_hold_neither_the_window_nor_the_third_one"
    one 3 'an agent is lost' "${itself}silent_accounts::a_stop_during_the_questions_leaves_the_agents_for_the_next_start"
    one 3 'right: "limit_unknown"' "${itself}a_window_leaves_the_start_to_the_person_where_it_may_cost_money"
    one 3 'right: "limit_unknown"' "${itself}a_window_asks_an_account_once_for_all_its_agents"
    one 3 'left: Null' "${itself}a_window_names_the_reset_that_a_stop_has_named_where_codex_is_silent"
    # The client that fails at once took the word away, so the agent stayed down.
    one 3 'right: "continued"' "${money}a_word_that_nothing_is_charged_outlives_both_silences_of_the_question" 'EndsAtOnce, Nothing'
    ;;
  old-person)
    one 3 'the person says that it may cost money' "${money}a_person_who_says_that_it_may_cost_money_is_heard_before_and_during_the_question"
    one 3 "the person's no stood in" "${money}a_persons_no_does_not_stand_in_for_a_word_that_no_longer_counts"
    one 3 'left: Null' "${itself}silent_accounts::two_silent_accounts_hold_neither_the_window_nor_the_third_one"
    one 3 'right: None' "${stop}waiting_letter::a_letter_says_that_nobody_can_ask_the_account"
    one 3 pass "${money}a_word_that_nothing_is_charged_outlives_both_silences_of_the_question"
    one 3 pass "${money}without_a_word_of_the_vendor_a_persons_no_counts_as_before"
    one 3 pass "${itself}where_it_costs_nothing_the_reset_of_another_agent_holds_nobody_back"
    ;;
  old-first)
    one 3 "the person's no stood in for a first word that is too old" "${money}a_first_word_without_new_limits_is_held_to_the_same" 'SaysOff, NoWordThenOld'
    one 3 pass "${money}without_a_word_of_the_vendor_a_persons_no_counts_as_before"
    one 3 pass "${money}a_new_word_without_new_limits_passes_neither_the_person_nor_an_earlier_charge"
    ;;
  old-reserve)
    # The client that fails at once took the reserve's word away, and the one that hangs left it.
    one 3 'right: "continued"' "${money}reserve::both_silences_bring_an_agent_back_at_ninety_nine_percent_where_nothing_is_charged" 'EndsAtOnce, Nothing'
    one 3 'the reserve went by a word that no longer holds' "${money}reserve::a_word_that_no_longer_holds_keeps_the_reserve_at_ninety_nine_percent" 'Hangs, SignInMeanwhile'
    one 3 pass "${money}reserve::a_persons_possible_keeps_the_reserve_at_ninety_nine_percent"
    one 3 pass "${money}reserve::a_used_up_limit_brings_nobody_back_where_nothing_is_charged"
    ;;
  old-notice)
    # The notice names no press for anybody, so the agent that waits for its person falls.
    one 3 'who starts the agent: stopped' "${notice}the_notice_asks_for_a_press_only_where_adehq_does_not_start_the_agent_itself" 'the notice in en'
    one 3 'left == right' "${words}each_restored_agent_has_a_line_with_what_became_of_it"
    one 3 pass "${words}an_agent_whose_limit_is_unknown_is_not_counted_as_restored"
    ;;
  switch)
    # The notice in each language: sent before the recoveries are open, and without the press.
    asks=the_notice_asks_for_a_press_only_where_adehq_does_not_start_the_agent_itself
    for language in en ru; do
      ADE1108_OFF=notice-early-$language one 2 'who starts the agent: has-a-line' "$notice$asks" "the notice in $language"
      ADE1108_OFF=notice-plain-$language one 2 'who starts the agent: stopped' "$notice$asks" "the notice in $language"
    done
    # Each reason that needs a person, left out alone.
    for reason in project_paused invalid_pick_policy session_open sign_in try_failed; do
      ADE1108_OFF=waits-$reason one 2 "a start that waits for a person: $reason" "${notice}a_recovery_that_waits_for_a_person_or_for_somebody_else_leaves_the_press_to_them"
    done
    export ADE1108_OFF=again
    for name in "${once[@]}"; do one 3 'one yes, one start' "$name"; done
    # One check of the vendor's word is off at a time, with each of the two silences first.
    for ADE1108_FIRST in ends hangs; do
      export ADE1108_FIRST
      silence=EndsAtOnce
      [[ $ADE1108_FIRST == hangs ]] && silence=Hangs
      off() { ADE1108_OFF=$1 one 2 "$3" "$money$2" "$silence, $4"; }
      off age a_word_too_old_at_the_decision_brings_nobody_back 'an old word' GrowsOld
      sign_in=a_word_for_another_sign_in_or_version_brings_nobody_back
      off newer-files "$sign_in" 'a word for something else' SignInBefore
      off sign-in "$sign_in" 'a word for something else' SignInMeanwhile
      off version "$sign_in" 'a word for something else' Version
      off contradiction a_contradicted_word_or_an_unreadable_answer_brings_nobody_back 'a contradicted word' Contradicted
      person=a_person_who_says_that_it_may_cost_money_is_heard_before_and_during_the_question
      off person "$person" 'the person says that it may cost money' PossibleBefore
      off person-then "$person" 'the person says that it may cost money' PossibleMeanwhile
      off reserve reserve::a_word_that_no_longer_holds_keeps_the_reserve_at_ninety_nine_percent 'the reserve went by a word that no longer holds' SignInMeanwhile
      off reserve reserve::a_persons_possible_keeps_the_reserve_at_ninety_nine_percent "the reserve went past the person's word" PossibleBefore
      off fallback a_persons_no_does_not_stand_in_for_a_word_that_no_longer_counts "the person's no stood in" GrowsOld
    done
    unset ADE1108_FIRST
    ADE1108_OFF=reason one 2 'an unreadable answer is no silence' "${money}a_contradicted_word_or_an_unreadable_answer_brings_nobody_back" 'Unreadable, Nothing'
    ADE1108_OFF=newer one 2 'the new word passed an earlier charge' "${money}a_new_word_without_new_limits_passes_neither_the_person_nor_an_earlier_charge" 'SaysOff, Contradicted'
    first=a_first_word_without_new_limits_is_held_to_the_same
    ADE1108_OFF=newer one 2 'the first word passed a charge' "$money$first" 'SaysOff, NoWordThenCharged'
    ADE1108_OFF=newer-age one 2 "the person's no stood in for a first word that is too old" "$money$first" 'SaysOff, NoWordThenOld'
    ;;
  *) echo "::error::no such list: $list"; exit 2 ;;
esac
exit "$wrong"
