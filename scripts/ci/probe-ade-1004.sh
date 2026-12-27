#!/usr/bin/env bash
# Probe for who pays when a closed window is opened again (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
broken=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*(ok|FAILED)$|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -160; failed=1; fi
}
# tell <file> <the arm that throws the reason away>
tell() {
  python3 - "$1" "$2" <<'PY' || exit 1
import sys
name, old = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
new = old.replace("Err(_) => ", "Err(cause) => { eprintln!(\"REFUSED {} {cause:?}\", entry.title); ").rstrip(",") + " }"
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
w=crates/ade-core/src/supervisor/window_close.rs
# Says in the log where the mend's own road ran.
marks() {
  tell $w "Err(_) => RestoreOutcome::Unavailable { reason: None },"
  change $w "Ok(Returned::Waits) => return Ok(Line::Waits)," "Ok(Returned::Waits) => { eprintln!(\"ROAD {} waits for its client\", entry.title); return Ok(Line::Waits) }"
  change $w "let told = self.pty.ask_who_pays(self, store, first);" "let told = self.pty.ask_who_pays(self, store, first); eprintln!(\"ROAD asked once for {} agents, silent {}, refused {}\", waiting.len(), told.as_ref().is_err_and(no_answer), told.is_err());"
}
# half <what> <the cases that have to fall, and no other>
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- $only --nocapture; told
  local fell; fell=$(sed -n "/^failures:$/,\$p" run.log | grep -aE "^    [a-z_:]+$" | sed "s/.*:://" | sort -u)
  local due; due=$(printf "%s\n" "$@" | sort -u)
  if [ -n "$fell" ] && [ "$fell" = "$due" ]; then echo "HALF RED: exactly the named cases fell"; failed=0
  else echo "HALF PROVES NOTHING, fell:"; echo "$fell"; echo "due:"; echo "$due"; failed=1; broken=1; fi
  git checkout -q HEAD -- crates
}
told() { grep -aE "REFUSED" run.log | cut -c1-900; grep -aE "^(ClaudeCode|Codex|the person's press)" run.log | cut -c1-900; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
reopened)
  echo "=== THE CASES"; run --no-fail-fast --lib -- unpressed::reopened:: window_close:: notifications:: whole_run:: --nocapture; told
  grep -aE "closed and open again|the store is closed|the core has ended|open after" run.log ;;
late-key|late-nobody)
  R=crates/ade-core/src/pty/lifecycle/roles/window_close.rs
  T=crates/ade-core/src/store/window_close.rs
  J="if row.is_none_or(|row| row.generation != entry.generation) {
            return self.restore_from_close(store, entry, Payer::Unasked);"
  P="        if told.is_ok() {
            return self.restore_from_close(store, entry, Payer::Plan);"
  only="unpressed::reopened::"
  # adehq goes through a late answer four seconds after it came, longer than the case looks for a row.
  change $w "$P" "        let row = (store.lock().expect(\"store poisoned\")).terminal(&entry.terminal_id)?;
        if row.is_none_or(|row| row.generation != entry.generation) {
            eprintln!(\"ROAD a late answer waits\");
            std::thread::sleep(Duration::from_secs(4));
        }
$P"
  # And the store settles an agent that is no longer on the list, also when nobody is left on it.
  change $T "        let Some(mut list) = self.restore_list()?.filter(of_this) else {
            return Ok(false);
        };" "        let mut list = match self.restore_list()? {
            Some(list) if !of_this(&list) => return Ok(false),
            Some(list) => list,
            None => RestoreList { tabs: Vec::new(), roles: Vec::new(), committed: true, opening: None },
        };"
  change $T "if list.roles.len() == waited {" "if false && list.roles.len() == waited {"
  if [ $PART = late-key ]; then
    change $R "            if row.id == entry.terminal_id
                && row.generation > entry.generation" "            if payer != Payer::Plan && row.id == entry.terminal_id
                && row.generation > entry.generation"
    change $R "if entry.waits && row.id == entry.terminal_id && row.generation > entry.generation {" "if payer != Payer::Plan && entry.waits && row.id == entry.terminal_id && row.generation > entry.generation {"
    half "a slow late key puts the row back" a_key_named_after_the_persons_press_puts_no_row_back
  else
    change $w "$J" "if false && row.is_none_or(|row| row.generation != entry.generation) {
            return self.restore_from_close(store, entry, Payer::Unasked);"
    half "a slow late word that nobody is signed in puts the row back" a_client_that_names_nobody_after_the_persons_press_puts_no_row_back a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row
  fi
  grep -aE "ROAD a late" run.log | sort | uniq -c ;;
signal)
  C=crates/ade-core/src/store/closing.rs
  M=crates/ade-core/src/supervisor/mod.rs
  silent=a_close_beside_a_silent_client_is_told_while_that_client_still_runs
  orders=the_later_of_the_stop_and_the_last_holder_gives_the_word_once
  none=a_failed_close_and_a_stop_without_its_proof_give_no_word
  echo "=== THE CASES"; run --no-fail-fast --lib -- store::closing:: silent_sign_in:: unpressed::reopened:: --nocapture; told
  ((failed)) && broken=1
  only="store::closing:: $silent"
  # As without the change: only the stop itself publishes, and only when it closes the store itself.
  change $C "            closing.changes(|state| {
                state.open = false;
                state.failed |= failed;
            });" "            let mut state = closing.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.open = false;
            state.failed |= failed;"
  change $M "            drop(store);
            if !closing" "            drop(store);
            closing.closing.stopped(prepared);
            if !closing"
  half "the last holder gives no word" $silent $orders $none
  grep -aqE "waiting for the word that the store is closed" run.log && echo "FELL ON THE SIGNAL" || { echo "NOT ON THE SIGNAL"; broken=1; }
  change $C "self.changes(|state| state.stopped = Some(stored));" "self.state.lock().unwrap_or_else(PoisonError::into_inner).stopped = Some(stored);"
  half "the stop gives no word when it comes second" $orders $none
  change $C "                state.failed |= failed;" "                state.failed |= failed && false;"
  half "a failed close gives the word" $none
  change $C "        if stored {" "        if stored || true {"
  half "a stop without its proof gives the word" $none
  R=crates/ade-core/src/accounts/whole_run.rs
  nothing=a_close_beside_a_silent_client_with_nothing_to_renew_names_nobody
  beside=a_close_beside_a_silent_client_beside_an_introduced_one_lets_both_end
  only="$silent $nothing $beside"
  change $R "Instant::now(), heeds.cut);" "Instant::now(), heeds.cut || true);"
  half "a stop cuts off every client" $silent $beside
  change $R "Instant::now(), heeds.cut);" "Instant::now(), heeds.cut && false);"
  half "a stop cuts off no client" $nothing
  change crates/ade-core/src/accounts/claude_question.rs "if self.status_renews_nothing() && !turn.beside() {" "if self.status_renews_nothing() {"
  half "a status beside an introduced client is cut off too" $beside
  u=ui/src/data/core-source.ts
  change $u "const PREVIOUS_CORE_UNSEEN_MS = 1_000;" "const PREVIOUS_CORE_UNSEEN_MS = 0;"
  echo "=== HALF the wait is told at once"
  bun x vitest run --config ui/vite.config.ts src/data/start-reason.test.ts > run.log 2>&1
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "Tests |^ *(×|FAIL)" | cut -c1-300
  if sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aqE "Tests +1 failed" && grep -aqE "FAIL.*only once it has lasted a second" <(sed -E 's/\x1b\[[0-9;]*m//g' run.log); then echo "HALF RED: exactly the named case fell"; else echo "HALF PROVES NOTHING"; broken=1; fi
  git checkout -q HEAD -- ui
  echo "=== THE PAGE"; bun x vitest run --config ui/vite.config.ts src/data src/ipc src/core src/i18n > run.log 2>&1 || failed=1
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "Tests |Test Files |^ *(×|FAIL)" | cut -c1-300 ;;
answers)
  M=crates/ade-core/src/supervisor/mod.rs
  R=crates/ade-core/src/accounts/whole_run.rs
  late=an_answer_after_the_passes_of_a_stop_is_stored_before_the_store_closes
  mute=a_question_that_stays_silent_holds_a_close_for_a_second_at_most
  unit=a_stop_waits_for_a_question_without_an_answer_and_for_no_other_client
  silent=a_close_beside_a_silent_client_is_told_while_that_client_still_runs
  beside=a_close_beside_a_silent_client_beside_an_introduced_one_lets_both_end
  next=an_answer_too_late_for_a_stop_is_asked_for_again_before_anybody_starts
  old=a_late_client_answer_during_an_orderly_stop_leaves_the_episode_open
  only="$late $mute $next $unit $silent $beside"
  echo "=== THE CASES, five times"
  for turn in 1 2 3 4 5; do run --no-fail-fast --lib -- $only $old --nocapture; grep -aE "closed after|the store keeps" run.log; done
  ((failed)) && broken=1
  change $M "if folders.awaits_answer() {" "if false && folders.awaits_answer() {"
  half "the stop does not wait for an answer" $late $mute $next
  grep -aqE "the answer was lost" run.log && echo "FELL ON THE LOST ANSWER" || { echo "NOT ON THE LOST ANSWER"; broken=1; }
  change $M "folders.wait_answers(drained_by)" "folders.wait_answers(drained_by + Duration::from_secs(30))"
  half "the wait has no bound of its own" $mute $next
  change $M "service.trace(\"account.answer_dropped\");" ""
  half "nothing tells of a question thrown away" $mute $next
  change $R "        state.unanswered.remove(folder);
        drop(state);
        self.leave_alone(folder);" "        drop(state);
        self.leave_alone(folder);"
  half "a client that is held is waited for" $unit
  change $R "turn.asks(input.is_some() && !introduces);" "turn.asks(true);"
  half "a status is waited for" $silent $beside
  change crates/ade-core/src/supervisor/duty.rs "episode.due_at.is_none_or(|due| due <= at)" "episode.due_at.is_none_or(|due| due <= at || true)"
  half "the next core does not keep the wait" $next
  grep -aqE "the wait is not over" run.log && echo "FELL ON THE WAIT" || { echo "NOT ON THE WAIT"; broken=1; } ;;
next-head|next-main)
  G=crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs
  cp scripts/ci/measure-next.rs "$RUNNER_TEMP/measure.rs"
  if [ $PART = next-main ]; then
    git fetch -q --depth 1 origin 684e51bc7e6b0245ca805a175c4c63badaae5283 && git checkout -qf 684e51bc7e6b0245ca805a175c4c63badaae5283 || exit 1
  fi
  echo "=== measured on $(git log -1 --format='%h %s')"
  cat "$RUNNER_TEMP/measure.rs" >> $G
  for turn in 1 2 3; do
    run --no-fail-fast --lib -- measured_next --nocapture
    grep -aE "NEXT " run.log; [ "$(grep -acE 'NEXT ' run.log)" = 6 ] || broken=1
  done ;;
measure-head|measure-main)
  G=crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs
  cp scripts/ci/measure-close.rs "$RUNNER_TEMP/measure.rs"
  if [ $PART = measure-main ]; then
    git fetch -q --depth 1 origin 684e51bc7e6b0245ca805a175c4c63badaae5283 && git checkout -qf 684e51bc7e6b0245ca805a175c4c63badaae5283 || exit 1
  fi
  echo "=== measured on $(git log -1 --format='%h %s')"
  cat "$RUNNER_TEMP/measure.rs" >> $G
  # The client stays silent for longer than any wait that is measured.
  change $G "held.release.recv_timeout(BOUND)" "held.release.recv_timeout(Duration::from_secs(60))"
  run --lib -- measured_closes --nocapture
  grep -aE "CLOSE " run.log; [ "$(grep -acE 'CLOSE ' run.log)" = 6 ] || failed=1 ;;
older-plan)
  run --no-fail-fast --lib -- account_plan:: ;;
older-rest)
  run --no-fail-fast --lib -- accounts:: window_close supervisor:: notifications:: recovery duty
  run --no-fail-fast --test conformance -- accounts_registry:: ;;
window-older)
  echo "=== THE WHOLE APP"; cargo test --locked -p ade-desktop > run.log 2>&1 || failed=1
  grep -aE "^error|^test result|^test .*FAILED$" run.log
  run --no-fail-fast --lib -- store:: supervisor:: installer desktop_daily pty::
  run --no-fail-fast --test service --test daily_backup
  cargo test --locked -p ade-platform --no-fail-fast > run.log 2>&1 || failed=1
  grep -aE "^error|^test result|^test .*FAILED$|^     Running" run.log ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
((broken)) && failed=1
exit "$failed"
