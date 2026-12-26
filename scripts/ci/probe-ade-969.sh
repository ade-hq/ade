#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only.
set -uo pipefail
failed=0
run() {
  echo "=== $*"
  cargo test --locked -p ade-core "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  grep -aE "^test result|^test .*(FAILED|paid_sign_in|a_key|key_pays)" run.log
  if ((status)); then
    if grep -qE '^error(\[|: could not compile)' run.log; then grep -aA14 '^error' run.log | head -200; fi
    # Whole: a filter has hidden what a failed case printed before.
    sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -400
    failed=1
  fi
}
# The old case of ADE-835 with its six ways of signing in: every line it prints, and the whole panic.
rounds() {
  for round in 1 2 3; do
    echo "=== round $round"
    cargo test --locked -p ade-core --features sandbox --lib -- --nocapture --test-threads=1 \
      a_new_core_starts_no_key_by_the_time > run.log 2>&1
    echo "exit $?"
    grep -q '^error' run.log && grep -aA14 '^error' run.log | head -60
    grep -aE "ran:|^test result" run.log | cut -c1-700
    grep -aA12 "panicked at" run.log | cut -c1-2500
  done
}
# The two cases of the restart after a reset, each line and the whole panic.
restarts() {
  for round in $(seq "$1"); do
    echo "=== round $round: $2"
    cargo test --locked -p ade-core --features sandbox --lib -- --nocapture --test-threads=1 "$2" > run.log 2>&1
    echo "exit $?"
    grep -q '^error' run.log && grep -aA14 '^error' run.log | head -60
    grep -aE "questions before|at the stop|the account that is asked|the person stops|the agent stands|nobody may run|^none|^possible|^unknown|^blocked|^test result" run.log | cut -c1-400
    grep -aA6 "panicked at" run.log | cut -c1-1500
  done
}
product_of() {
  for file in $(git diff --name-only "$1" HEAD -- crates/ade-core/src | grep -vE '/tests/|/tests\.rs'); do
    if git cat-file -e "$1:$file" 2>/dev/null; then git checkout -q "$1" -- "$file" || exit 1; fi
  done
  sed -i '/^ *unanswered: None,$/d' crates/ade-core/src/notifications/tests.rs
  # The words of the new notice are not in the old product.
  git checkout -q "$1" -- crates/ade-core/src/notifications/tests/language.rs
}
# Takes one rule out of the wait for a silent client.
without() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, rule, instead = sys.argv[1:]
text = open(name).read()
assert text.count(rule) == 1, rule
open(name, "w").write(text.replace(rule, instead))
PY
  git diff --stat
}
silent=crates/ade-core/src/pty/lifecycle/managed_plan/silence.rs
own=crates/ade-core/src/accounts/moves.rs
again() {
  for round in $(seq "$1"); do run --features sandbox --lib -- --test-threads=1 "${@:2}"; done
}
ended=(a_new_core_starts_no_key_by_the_time an_ended_agent_comes_back_on_its_own_token
  by_the_time_an_agent_goes_on_where_the_client_names a_key_is_no_way_back_by_the_time
  a_token_carries_the_agents_own_session)
# Each case alone, with every line it prints and the whole panic.
told() {
  for name in "$@"; do
    echo "=== $name"
    cargo test --locked -p ade-core --features sandbox --lib -- --nocapture --test-threads=1 "$name" > run.log 2>&1
    status=$?; echo "exit $status"; if ((status)); then failed=1; fi
    grep -aA14 -E '^error(\[|: could not compile)' run.log | head -60
    grep -aE "another agent:|a new session began|ran: body|in the settings|a stored token,|the account stands as|^test result|^running" run.log | cut -c1-400
    grep -aA6 "panicked at" run.log | cut -c1-1500
  done
}
night() {
  cargo test --locked -p ade-core --features sandbox --lib -- --nocapture --test-threads=1 "$1" > run.log 2>&1
  status=$?; echo "$1: exit $status"; if ((status)); then failed=1; fi
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -60
  grep -aE "^no room|^room:|^at the stop|^test |^test result" run.log | cut -c1-700
  grep -aA6 "panicked at" run.log | cut -c1-1500
}
case $PART in
ended_head)
  for round in 1 2 3; do echo "=== round $round"; told "${ended[@]}"; done
  echo "HEAD failed=$failed"
  ;;
ended_red)
  # The product before an ended agent came back on a token, with the cases of now.
  git checkout -q b015d56e43603f580dfffa933f28bdda8ed10017 -- crates/ade-core/src/accounts/moves.rs \
    crates/ade-core/src/pty/lifecycle/moves.rs crates/ade-core/src/pty/lifecycle/roles/recovery.rs || exit 1
  told "${ended[@]}"
  echo "BEFORE failed=$failed"; failed=0
  ;;
ended_main)
  # main as it is, with nothing of the head but the file of this case, which only gained the case.
  main=7d3466f6343ac44b7504b7973346231c6ac5bb36
  file=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset.rs
  git diff --numstat $main HEAD -- $file
  git rm -rq crates && git checkout -q $main -- crates contracts ui docs && git checkout -q HEAD -- $file || exit 1
  told by_the_time_an_agent_goes_on_where_the_client_names a_new_core_starts_no_key_by_the_time
  echo "MAIN failed=$failed"; failed=0
  ;;
token_head)
  again 10 an_old_reading_beside_a_silent a_reset_sends_an_agent_in_the_persons_codex_folder
  again 3 a_token_carries_the_agents_own_session a_reset_sends_an_agent_on_where_a_token \
    a_reset_writes_the_line_to_a_dialogue_where_a_token an_automatic_move_takes_nobody
  ;;
token_red2)
  without "$own" '_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}' '_ if names_a_token(row, &live) => {}'
  without "$own" 'Some(live) if whose == Whose::AgentsOwn && names_a_token(row, &live) => Ok(()),' 'Some(live) if names_a_token(row, &live) => Ok(()),'
  told a_token_carries_the_agents_own_session an_automatic_move_takes_nobody
  echo "ANYONE failed=$failed"; failed=0
  ;;
mend_head)
  # The new case three times, and the other cases of the silent client beside it.
  for round in 1 2 3; do echo "=== round $round"; night a_reserve_that_ended_in_the_same_night; done
  night silent_sign_in::
  echo "HEAD failed=$failed"
  ;;
mend_red)
  without crates/ade-core/src/pty/lifecycle/managed_plan.rs 'silence::Due::Stops | silence::Due::Over if changed => {}' 'silence::Due::Stops if changed => {}'
  night a_reserve_that_ended_in_the_same_night
  echo "WITHOUT THE LINE failed=$failed"; failed=0
  ;;
mend_window)
  bun run test:ui silent-sign-in kept-reserve moves > ui.log 2>&1 || failed=1
  sed 's/\x1b\[[0-9;]*m//g' ui.log | tail -30
  echo "HEAD failed=$failed"
  git checkout -q 3507fcbfe35ff731a38d5e7943f2196e29a3e71b -- ui/src/core/moves.ts
  bun run test:ui silent-sign-in > ui.log 2>&1; echo "exit $?"
  sed 's/\x1b\[[0-9;]*m//g' ui.log | grep -E "✗|×|FAIL|AssertionError|^ +[-+] |Tests|silent-sign-in.test.ts:" | head -30
  git checkout -q HEAD -- ui
  bun run test:ui > ui.log 2>&1 || failed=1
  sed 's/\x1b\[[0-9;]*m//g' ui.log | tail -8
  ;;
tokens)
  cases=(a_lead_starts_no_other_agent_where_a_token no_session_begins_after_a_stop_where_a_token)
  for round in 1 2 3; do echo "=== round $round"; told "${cases[@]}"; done
  echo "HEAD failed=$failed"
  echo "=== the two rules opened to every account"
  without "$own" '_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}' '_ if names_a_token(row, &live) => {}'
  without "$own" 'Some(live) if whose == Whose::AgentsOwn && names_a_token(row, &live) => Ok(()),' 'Some(live) if names_a_token(row, &live) => Ok(()),'
  failed=0; told "${cases[@]}"; echo "ANYONE failed=$failed"
  git checkout -q HEAD -- crates
  echo "=== the product of main"
  main=7d3466f6343ac44b7504b7973346231c6ac5bb36
  tests=crates/ade-core/src/ipc/control/tests/account_plan
  git rm -rq crates && git checkout -q $main -- crates contracts ui docs || exit 1
  git checkout -q HEAD -- $tests.rs $tests/choice.rs $tests/standing.rs $tests/paid_sign_in.rs $tests/paid_sign_in/unpressed.rs || exit 1
  python3 scripts/ci/trim969.py || exit 1
  failed=0; told "${cases[@]}"; echo "MAIN failed=$failed"; failed=0
  ;;
token_red)
  echo "=== RED 1: a token stops the agent's own session"
  without "$own" '_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}' '_ if row.account.id.is_empty() => {}'
  run --features sandbox --lib -- a_token_carries_the_agents_own_session a_reset_sends_an_agent_on_where_a_token_of
  git checkout -q HEAD -- crates
  echo "=== RED 2: a token takes an agent from elsewhere"
  without "$own" '_ if whose == Whose::AgentsOwn && names_a_token(row, &live) => {}' '_ if names_a_token(row, &live) => {}'
  run --features sandbox --lib -- a_token_carries_the_agents_own_session an_automatic_move_takes_nobody
  git checkout -q HEAD -- crates
  echo "=== RED 3: a token in the settings stops the agent's own session"
  without crates/ade-core/src/accounts/billing_route.rs 'token && key.eq_ignore_ascii_case(CLAUDE_TOKEN)' 'token && key.is_empty()'
  run --features sandbox --lib -- a_token_carries_the_agents_own_session a_reset_sends_an_agent_on_where_a_token_of
  git checkout -q HEAD -- crates
  echo "=== RED 4: an old reading is no silence"
  without "$silent" 'if !of_a_reserve && crate' 'if of_a_reserve && crate'
  run --features sandbox --lib -- an_old_reading_beside_a_silent
  git checkout -q HEAD -- crates
  failed=0
  ;;
silence_head)
  for name in an_answer_within_the_hour an_hour_of_silence a_core_that_was_closed_for_longer \
    a_persons_word_in_between an_old_reading_beside_a_silent a_silent_client_is_named; do
    restarts 3 "$name"
  done
  ;;
silence_red_1)
  # The end of the hour is not told, then the time of the next question is not written before it.
  without "$silent" 'Ok(over && !brings_a_try(skipped))' 'Ok(over && skipped.is_empty())'
  restarts 1 an_hour_of_silence
  git checkout -q HEAD -- crates
  without "$silent" 'skip.until = Some(timestamp(at.saturating_add(TRY_MS)));' 'skip.until = Some(timestamp(at));'
  restarts 1 an_hour_of_silence
  git checkout -q HEAD -- crates
  # A core that comes back after the hour asks once more.
  without "$silent" 'at >= first.saturating_add(LAST_MS + TRY_MS)' 'at < first'
  restarts 1 a_core_that_was_closed_for_longer
  ;;
silence_red_2)
  # A person's stop does not end the questions, then an old reading is no silence, then no
  # question follows at all.
  without "$silent" 'if mark.stop.is_some() {' 'if row.id.is_empty() && mark.stop.is_some() {'
  restarts 1 a_persons_word_in_between
  git checkout -q HEAD -- crates
  without "$silent" 'if !of_a_reserve && crate' 'if of_a_reserve && crate'
  restarts 1 an_old_reading_beside_a_silent
  git checkout -q HEAD -- crates
  without "$silent" '            skip.until = Some(timestamp(at.saturating_add(TRY_MS)));
            asks.push(skip.account_id.clone());' '            stops = true;'
  restarts 1 an_answer_within_the_hour
  ;;
restarts_head)
  restarts 3 a_reading_with_room_restarts_no_agent
  restarts 3 a_restart_asks_for_the_limits_first
  ;;
restarts_red)
  product_of 98f84420c && restarts 1 a_restart_asks_for_the_limits_first
  git checkout -q HEAD -- crates
  product_of 1c0925e00baa8bd58f920ca95e168b528c6904be && restarts 1 a_reading_with_room_restarts_no_agent
  ;;
old_part_one) git checkout -q 1c0925e00baa8bd58f920ca95e168b528c6904be -- crates && rounds ;;
old_before_words) git checkout -q c127d606c5dda2a99ba7d6cd37946f36e7807d7c -- crates && rounds ;;
old_head) rounds ;;
quiet_head)
  restarts 3 unreadable_limits_leave_the_word
  restarts 3 a_reading_with_room_begins_no_session_after_a_stop
  restarts 3 a_silent_other_account_is_asked_again
  restarts 3 on_a_plan_of_an_organisation
  ;;
quiet_red)
  # The commit before the silent client was refused, then the one that refused it and asked no more.
  product_of 13cf0a9b35847dc88c8772a92327d1b707528aca && restarts 1 unreadable_limits_leave_the_word
  git checkout -q HEAD -- crates
  product_of e7ce7d320a0628b3e128c793d45f46c0dd47120a
  restarts 1 a_reading_with_room_begins_no_session_after_a_stop
  restarts 1 a_silent_other_account_is_asked_again
  git checkout -q HEAD -- crates
  ;;
plan_red)
  # Without the person's word on extra charges, then with a plan of an organisation as no answer.
  file=crates/ade-core/src/accounts/moves.rs
  python3 - "$file" <<'PY' || exit 1
import sys
name = sys.argv[1]
text = open(name).read()
rule = 'if !non_metered(row) {\n            return Err((false, "metered"));'
assert text.count(rule) == 1
open(name, "w").write(text.replace(rule, rule.replace("!non_metered(row)", "!non_metered(row) && row.account.id.is_empty()")))
PY
  git diff --stat; restarts 1 on_a_plan_of_an_organisation
  git checkout -q HEAD -- crates
  file=crates/ade-core/src/accounts/claude_question.rs
  python3 - "$file" <<'PY' || exit 1
import sys
name = sys.argv[1]
text = open(name).read()
rule = "Asked::Unable(..) | Asked::Said(Some(Said::Organisation), _) => return Ok(stored()),"
assert text.count(rule) == 1
open(name, "w").write(text.replace(rule, "Asked::Unable(..) => return Ok(stored()),"))
PY
  git diff --stat; restarts 1 on_a_plan_of_an_organisation
  ;;
library_1 | library_2 | library_3) run --features sandbox --lib -- account_plan:: ;;
stores) run --features sandbox --lib -- store:: usage:: pick:: accounts:: wire:: ipc::tests introduction:: --skip account_plan:: ;;
rest)
  run --features sandbox --lib -- --skip account_plan:: --skip store:: --skip usage:: --skip pick:: \
    --skip accounts:: --skip wire:: --skip ipc::tests --skip introduction::
  ;;
files)
  names=()
  for file in crates/ade-core/tests/*.rs; do names+=(--test "$(basename "$file" .rs)"); done
  run --features test-loopback,sandbox --no-fail-fast "${names[@]}"
  ;;
clippy)
  cargo clippy --locked --workspace --all-targets -- -D warnings || failed=1
  cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || failed=1
  ;;
unit) bun run test:ui || failed=1 ;;
red | red_first | red_memory)
  if [[ $PART == red_first ]]; then BEFORE=98f84420c; fi
  if [[ $PART == red_memory ]]; then BEFORE=e6a2122039ce03b2235ef8079c86dc489ad02de4; fi
  # The cases on the product as main has it: each has to fail as a test, not as a build.
  files=$(git diff --name-only "$BEFORE" HEAD -- crates/ade-core/src ui/src | grep -vE '/tests/|/tests\.rs|\.test\.ts')
  echo "$files"
  for file in $files; do
    if git cat-file -e "$BEFORE:$file" 2>/dev/null; then git checkout -q "$BEFORE" -- "$file" || exit 1; fi
  done
  if [[ $PART == red_memory ]]; then
    run --features sandbox --lib -- a_key_that_the_client_named_on_one_road unreadable_limits_leave_the_word
    exit 0
  fi
  if [[ $PART == red_first ]]; then
    run --features sandbox --lib -- a_restart_asks_for_the_limits_first a_folder_without_the_question
    exit 0
  fi
  run --features sandbox --lib -- paid_sign_in a_key_pays projects_settings_choose_a_key signed_in_with_a_key
  bun run test:ui billing-text 2>&1 | tail -60
  failed=0
  ;;
esac
exit "$failed"
