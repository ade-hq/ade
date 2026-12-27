#!/usr/bin/env bash
# Probe for ADE-1066, on its own branch only.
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
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
# half <what> <case=words of its panic>...: exactly these cases of $only fall, each on the words named.
half() {
  local what=$1; shift
  echo "=== HALF $what"; git diff -U0 -- crates | grep -a "^[-+@]"
  [ -n "${DRY:-}" ] && { git checkout -q HEAD -- crates; return; }
  local before=$failed
  run --no-fail-fast --lib -- $only
  if python3 - "$@" <<'PY'
import re, sys
due = dict(one.split("=", 1) for one in sys.argv[1:])
log = open("run.log", encoding="utf8", errors="replace").read()
fell = {m[1].split("::")[-1]: m[2] for m in
        re.finditer(r"^---- (\S+) stdout ----\n(.*?)(?=^---- |^failures:$)", log, re.S | re.M)}
good = bool(fell) and set(fell) == set(due)
for case, said in fell.items():
    panic = said[said.find("panicked at"):]
    named = case in due and due[case] in panic
    good &= named
    print("FELL", case, "on the named words" if named else "ON OTHER WORDS:\n" + panic[:900])
print("never fell:", sorted(set(due) - set(fell)))
sys.exit(not good)
PY
  then echo "HALF RED: exactly the named cases fell, on the named words"; failed=$before
  else echo "HALF PROVES NOTHING"; failed=1; fi
  git checkout -q HEAD -- crates
}
C=crates/ade-core/src
P=ipc::control::tests::account_plan
B=$C/pty/brought_back.rs
only=standing::brought_back
W=$C/tasks/wait.rs
E=$C/cli/events.rs
opened=a_letter_begins_no_turn_there_until_the_person_writes
changed=no_letter_begins_a_turn_once_the_payer_has_changed_during_the_work
known=an_agent_that_was_started_on_another_payer_gets_its_letters
other=another_payer_than_the_one_from_the_start_keeps_the_letters
silent=a_silent_client_keeps_the_letter_until_it_names_the_plan
minute=one_answer_serves_the_letters_of_its_minute
same=an_answer_counts_only_for_the_sign_in_that_it_was_given_for
entry=a_change_during_the_work_tells_the_person_once
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1 ;;
cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- $only mail_wake open_wait dispatch_wake unread dialogue asked_before_the_line
  done ;;
waits)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::changed_wait brought_back::lifted cli::events tasks::ci_receipts::tests::event_wait tasks::tests::mail
  done ;;
brought)
  echo "=== THE MOMENT OF THE CHANGE"
  cargo test --locked -p ade-core $F --lib -- a_command_of_the_agent_is_named --nocapture 2>&1 | grep -aE "a letter (true|false)|at once|^test result"
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back
  done ;;
word-halves-lift)
  only="brought_back::lifted --skip the_sender --skip held_events --skip a_quick --skip after_three --skip a_connection --skip whoever"
  once=the_letters_come_once_after_the_person_lets_the_agent_go_on
  plan=the_word_is_over_once_the_plan_has_paid_again
  payer=the_word_is_for_the_payer_that_the_person_was_shown
  silence=the_person_lets_the_agent_go_on_while_the_client_is_silent
  open=an_open_wait_hands_over_all_in_order_after_the_press
  event=the_tab_says_that_an_event_waits_without_a_letter
  change $B 'read.keeps = changed && !lifted;' 'read.keeps = { let _ = lifted; changed };'
  half "the press lifts nothing" "$once=the message" "$plan=the message" "$payer=the message" "$open=what waited, after the press"
  change $B 'question.silent_since = silent.then(|| began.unwrap_or_else(now));' 'question.silent_since = { let _ = silent; None };'
  half "nobody says that the client is silent" "$silence=silence is not shown" "$event=nothing says that an event waits" ;;
word-halves-asking)
  only="lifted::the_sender lifted::held_events lifted::a_quick lifted::after_three lifted::a_connection lifted::whoever"
  sender=the_sender_reads_that_its_letter_waits_and_why
  events=held_events_come_once_and_in_order_after_the_lift
  quick=a_quick_answer_shows_nobody_that_adehq_was_asking
  after=after_three_seconds_the_letter_says_once_that_adehq_is_asking
  U=$C/pty/unread.rs
  change $C/tasks/mail.rs 'message.delivery.kept = kept;' ''
  half "the list leaves the reason out" "$sender=why the letter waits" "$quick=the news of the letter" "$after=the news of the letter"
  change $B '        self.letters_say_why(service, &store);
    }' '        let _ = Self::letters_say_why;
    }'
  half "nobody hears that the reason took that place" "$quick=the news of the letter" "$after=the news of the letter"
  only="lifted::the_sender lifted::a_quick lifted::after_three lifted::a_connection lifted::whoever"
  sender=the_sender_reads_that_its_letter_waits_and_why
  quick=a_quick_answer_shows_nobody_that_adehq_was_asking
  after=after_three_seconds_the_letter_says_once_that_adehq_is_asking
  cut=a_connection_cut_during_the_question_neither_loses_nor_doubles_the_letter
  task=whoever_gives_a_task_hears_what_became_of_it
  D=$C/ipc/dispatch.rs
  change $B 'row.is_some_and(|(row, _)| service.pty.asks_long(&row.account.id))' 'row.is_none_or(|(row, _)| service.pty.asks_long(&row.account.id) || true)'
  half "the letter says at once that adehq is asking" "$sender=why the letter waits" "$quick=what became of it" "$after=the other request comes first" "$task=why it waits"
  change $D 'Ok(Some(answer)) => crate::tasks::outcome::Outcome::of(self, request, answer),' 'Ok(Some(answer)) => crate::tasks::outcome::Outcome::of(self, request, answer).filter(|_| false),'
  half "the answer does not wait" "$sender=why the letter waits" "$quick=what became of it" "$after=the other request comes first" "$cut=the second try" "$task=why it waits"
  change $D '                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let answer = outcome.finish(answer).await;' '                let trace = call.trace;
                let answer = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(outcome.finish(answer))
                });
                tokio::spawn(async move {
                    let _active = active;'
  half "the other requests of the connection wait too" "$after=the other request comes first"
  change $C/supervisor/mod.rs '|service| service.pty.says_who_is_asked(service)' '|service| { let _ = service; }'
  half "nobody hears that adehq is asking" "$after=the news of the letter" ;;
command-half)
  only=brought_back::lifted
  change $C/pty/mod.rs 'matches!(wait.reason, WaitReason::Unread | WaitReason::PayerChanged)' 'matches!(wait.reason, WaitReason::Unread)'
  half "another payer hides the command" "a_command_of_the_agent_is_named_beside_another_payer=its command beside the payer" ;;
wait-halves)
  only="brought_back::changed_wait cli::events"
  over=an_open_wait_hands_over_no_letter_after_the_change
  says=a_wait_that_runs_out_says_whether_its_end_is_held
  once=an_open_wait_asks_the_client_once_for_a_letter
  last=a_wait_asks_once_who_pays_before_it_runs_out
  past=a_held_wait_goes_on_past_its_own_end
  names=the_last_slice_of_a_wait_names_its_end
  single=a_single_look_hands_nothing_over_and_asks_nobody
  word=the_word_of_a_delivery_comes_only_while_the_turn_runs
  over_at_once=a_single_look_is_over_at_once_and_says_what_is_held
  change $W '!pty.wait_may_end(&self.service, store, tab, ends)' '{ let _ = (tab, ends); false }'
  half "the wait asks nobody whether it may end" "$over=the wait handed a letter over" "$says=something was handed over" "$once=questions" "$last=it ended before the answer" "$single=the look: " "$word=after the turn"
  change $W 'let ends = ends || !met.is_empty() && !self.looks;' 'let ends = { let _ = ends; !met.is_empty() && !self.looks };'
  half "the client is not asked where nothing is brought" "$last=it ended before the answer"
  change $W 'later.held = Some(true);' 'later.held = None;'
  half "the answer does not say that the end is held" "$says=the end is held" "$last=it ended before the answer" "$single=the look says it" "$word=after the turn"
  change $C/pty/unread.rs '        // An open wait hands nothing over there either.
        return false;' '        let waits = &service.mail.waits;
        return waits.takes_notice_now(&adapter.binding.role_id, terminal, process.generation, task);'
  half "a held wait counts as a reader" "$over=who reads a letter"
  change $C/pty/managed.rs 'asked.payer_changed = process.payer_changed();' 'asked.payer_changed = process.payer_changed().filter(|_| false);'
  half "the change has no entry beside a held wait" "$over=the row is silent"
  change $E '.filter(|end| !held || now < *end)' '.filter(|_| { let _ = held; true })'
  half "the command ends at its own end though it is held" "$past=past its own end"
  change $E '(left <= u128::from(wait_ms))' '(left <= u128::from(wait_ms) || left > 0)'
  half "every slice names the end" "$names=an earlier slice"
  change $W 'let ends = ends || !met.is_empty() && !self.looks;' 'let ends = { let _ = self.looks; ends || !met.is_empty() };'
  half "a single look asks the client" "$single=the look: "
  change $W 'if self.confirms && pty.turn_runs(store, tab) {' 'if self.confirms && { let _ = pty.turn_runs(store, tab); true } {'
  half "the word of a delivery is never held" "$word=after the turn"
  change $W 'if self.confirms && pty.turn_runs(store, tab) {' 'if self.confirms && { let _ = pty.turn_runs(store, tab); false } {'
  half "the word of a delivery is always held" "$word=while the turn runs"
  change $E '        && !looks
' '        && { let _ = looks; true }
'
  half "a single look waits like the rest" "$over_at_once=a look that waits" ;;
lift-halves)
  only="brought_back::lifted --skip the_sender --skip held_events --skip a_quick --skip after_three --skip a_connection --skip whoever"
  once=the_letters_come_once_after_the_person_lets_the_agent_go_on
  plan=the_word_is_over_once_the_plan_has_paid_again
  payer=the_word_is_for_the_payer_that_the_person_was_shown
  silence=the_person_lets_the_agent_go_on_while_the_client_is_silent
  open=an_open_wait_hands_over_all_in_order_after_the_press
  event=the_tab_says_that_an_event_waits_without_a_letter
  change $B 'read.keeps = changed && !lifted;' 'read.keeps = { let _ = lifted; changed };'
  half "the press lifts nothing" "$once=the message" "$plan=the message" "$payer=the message" "$open=after the press"
  change $B 'row.filter(|_| shown.is_some_and(|shown| shown.id == args.id))' 'row.filter(|_| { let _ = &shown; true })'
  half "an old button lifts what is there now" "$payer=an old button"
  change $B 'is_some_and(|word| word.payer.as_ref().is_some_and(same));' 'is_some_and(|word| { let _ = same; word.payer.is_some() });'
  half "the word is for every payer" "$payer=the word went over to another payer"
  change $B '(changed || read.word.as_ref().is_some_and(|word| word.payer.is_some()))' 'changed'
  half "the plan does not end the word" "$plan=the message"
  change $B 'let mut goes_on = word.signed_in.still_stands(service, Some(&row));' 'let mut goes_on = true;'
  half "a renewed sign-in is not asked about" "$plan=questions about the renewed sign-in"
  change $B 'question.silent_since = silent.then(|| began.unwrap_or_else(now));' 'question.silent_since = { let _ = silent; None };'
  half "nobody says that the client is silent" "$silence=silence is not shown"
  change $B 'if read.keeps && !told {' 'if read.keeps && { let _ = told; true } {'
  half "each look is another change" "$once=one change has one id" "$plan=payer_changed" "$payer=payer_changed" "$open=payer_changed"
  change $B 'let waiting = letters || read.holds_event();' 'let waiting = letters;'
  half "only a letter makes the tab say it" "$event=nothing says that an event waits"
  change $B '            process.forgets_an_event();' '            let _ = process;'
  change $B '(self.event_held_at).is_some_and(|at| (0..LOOK_AGAIN_MS).contains(&(now() - at)))' 'self.event_held_at.is_some()'
  half "the note outlives the wait" "$event=the line outlived the wait"
  change $B 'is_some_and(|word| word.about == args.id)' 'is_some_and(|word| { let _ = &word.about; false })'
  half "a second press is refused" "$once=payer_changed" ;;
sender-halves)
  only="lifted::the_sender lifted::held_events lifted::a_quick lifted::after_three lifted::a_connection lifted::whoever"
  sender=the_sender_reads_that_its_letter_waits_and_why
  events=held_events_come_once_and_in_order_after_the_lift
  quick=a_quick_answer_shows_nobody_that_adehq_was_asking
  after=after_three_seconds_the_letter_says_once_that_adehq_is_asking
  U=$C/pty/unread.rs
  change $C/tasks/mail.rs 'message.delivery.kept = kept;' ''
  half "the list leaves the reason out" "$sender=why the letter waits" "$quick=Elapsed" "$after=Elapsed"
  change $B '        self.letters_say_why(service, &store);
    }' '        let _ = Self::letters_say_why;
    }'
  half "nobody hears that the reason took that place" "$quick=Elapsed" "$after=Elapsed"
  change $U '                resume_by_owner,
                kept,' '                resume_by_owner,
                kept: None,'
  half "the answer about the task leaves the reason out" "$sender=why the task waits"
  change $W '        if held {' '        if held && unread(None, 1)?.first().is_none_or(|one| one.kind != TaskMailKind::Notice) {'
  half "only letters are held" "$events=the wait handed an event over" ;;
asking-halves)
  only="lifted::the_sender lifted::a_quick lifted::after_three lifted::a_connection lifted::whoever"
  sender=the_sender_reads_that_its_letter_waits_and_why
  quick=a_quick_answer_shows_nobody_that_adehq_was_asking
  after=after_three_seconds_the_letter_says_once_that_adehq_is_asking
  cut=a_connection_cut_during_the_question_neither_loses_nor_doubles_the_letter
  task=whoever_gives_a_task_hears_what_became_of_it
  D=$C/ipc/dispatch.rs
  change $B 'row.is_some_and(|(row, _)| service.pty.asks_long(&row.account.id))' 'row.is_none_or(|(row, _)| service.pty.asks_long(&row.account.id) || true)'
  half "the letter says at once that adehq is asking" "$sender=why the letter waits" "$quick=what became of it" "$after=ipc/control/tests.rs" "$task=why it waits"
  change $D 'Ok(Some(answer)) => crate::tasks::outcome::Outcome::of(self, request, answer),' 'Ok(Some(answer)) => crate::tasks::outcome::Outcome::of(self, request, answer).filter(|_| false),'
  half "the answer does not wait" "$sender=why the letter waits" "$quick=what became of it" "$after=ipc/control/tests.rs" "$cut=the second try" "$task=why it waits"
  change $D '                let trace = call.trace;
                tokio::spawn(async move {
                    let _active = active;
                    let answer = outcome.finish(answer).await;' '                let trace = call.trace;
                let answer = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(outcome.finish(answer))
                });
                tokio::spawn(async move {
                    let _active = active;'
  half "the other requests of the connection wait too" "$after=ipc/control/tests.rs"
  change $C/supervisor/mod.rs '|service| service.pty.says_who_is_asked(service)' '|service| { let _ = service; }'
  half "nobody hears that adehq is asking" "$after=Elapsed"
  change $B 'question.said.is_none() && question.takes_long()' 'question.takes_long()'
  half "it is said over and over" "$after=how often it was said" ;;
halves)
  # The cases of the open wait have halves of their own.
  only="$only --skip changed_wait --skip lifted"
  change $B 'paid_elsewhere(service, &row, None, cwd)),' 'paid_elsewhere(service, &row, None, cwd)).filter(|_| false),'
  half "nothing is known at the start" "$known=the message" "$other=the message" "$opened=the message"
  change $B 'known == elsewhere || confirmed' 'let _ = confirmed; true'
  half "anything known at the start is enough" "$other=a letter on"
  change $B 'known == elsewhere || confirmed' 'let _ = confirmed; known == elsewhere'
  half "the client that confirms the key of the settings names another one" "$known=the message"
  change $B '                Some((None, None))' '                Some((None, Some(SignedIn::answered(service, &row, before))))'
  half "silence counts as the plan" "$silent=a letter began a turn on silence"
  change $B '.filter(|(_, question)| !question.asked_at.is_some_and(lately))' ''
  half "the client is asked at every look" "$silent=not before the minute is over"
  change $B 'if !service.pty.plan_pays(service, &row) {' 'if false {'
  half "nobody is asked before a letter" "$changed=a letter began a turn on SignIn" "$silent=waiting for the question" "$minute=questions, letter 1" "$same=a letter on an answer for another sign-in"
  change $B 'lately(*at) && signed_in.still_stands(service, Some(row))' '{ let _ = signed_in; lately(*at) }'
  half "an answer counts for any sign-in" "$same=a letter on an answer for another sign-in"
  change $B 'if stands && !service.pty.asked_about(service, &row) {' 'if false {'
  half "another sign-in is no reason to ask again" "$changed=the message"
  change $B '            drop(questions);
            self.reads_the_payer_again();' ''
  half "the row does not learn of the answer" "$changed=SignIn(\"api_key\")"
  change $B 'is_some_and(|(_, changed, ..)| *changed);' 'is_some_and(|(_, changed, ..)| *changed && !process.person_wrote());'
  half "a plain message lifts the hold" "$changed=a plain message let a letter through"
  change $C/agents/waits.rs '            Some(wait) => Ok(Some(wait.into())),
            None => unread' '            Some(mut wait) => {
                let letters = store.role_queued_mail(&tab.binding.role_id)?.len();
                wait.id = format!("{}:{letters}", wait.id);
                Ok(Some(wait.into()))
            }
            None => unread'
  half "the entry is of the letters and not of the change" "$entry=notifications for one change"
  change $C/pty/open_wait.rs '        keeps_letters(service, store, terminal, &process, adapter);' '        let _ = keeps_letters;'
  half "only a letter makes the change known" "$entry=the notice without a letter"
  change $C/wire/terminals.rs 'WaitReason::PayerChanged => self.payer_changed,' 'WaitReason::PayerChanged => true,'
  half "a window that does not know the reason gets it" "$entry=an older window"
  change $C/pty/unread.rs 'if matches!(waker(adapter), Waker::Core)
' 'if matches!(waker(adapter), Waker::Nobody)
'
  half "a letter behind a silent client asks the person to write" "$silent=a row while the client is silent" ;;
standing) run --no-fail-fast --lib -- $P::standing ;;
tasks) run --no-fail-fast --lib -- tasks:: cli:: ;;
paid) run --no-fail-fast --lib -- $P::paid_sign_in ;;
plan) run --no-fail-fast --lib -- $P --skip $P::standing --skip $P::paid_sign_in ;;
control) run --no-fail-fast --lib -- ipc::control --skip $P ;;
files) run --no-fail-fast --test '*' ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
