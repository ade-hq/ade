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
    print("  said before:", said[:said.find("thread '")].strip()[-200:])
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
M=$C/accounts/moves.rs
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
brought)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back
  done
  run --no-fail-fast --lib -- cli:: ;;
long)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::long_silence
  done ;;
touched)
  run --no-fail-fast --lib -- cli::events account_plan::standing opencode dialogue mail_wake open_wait payer --skip brought_back ;;
mend-halves-payer)
  only="brought_back::lifted::a_press_on_silence brought_back::lifted::the_person_lets"
  change $B 'Some(silent).filter(|(_, about)| *about == there)' '{ let _ = there; Some(silent) }'
  half "the line about silence is for every sign-in" "a_press_on_silence_is_for_the_sign_in_that_was_asked_about=a press for another sign-in"
  only="brought_back::lifted::a_payer_of brought_back::lifted::the_word_is"
  both=a_payer_of_the_settings_and_one_of_the_client_do_not_hide_each_other
  change $M 'settings: self.settings.clone().filter(|_| !known),' 'settings: self.settings.clone().filter(|_| !known && self.sign_in.is_none()),'
  half "the key of the client hides what the settings name" "$both=one payer hides the other"
  change $M '.filter(|_| !meant && self.sign_in != agreed.sign_in)' '.filter(|_| !meant && self.settings.is_none() && self.sign_in != agreed.sign_in)'
  half "what the settings name hides the key of the client" "$both=one payer hides the other"
  only="lifted::a_payer_of lifted::a_stored_key changed_payer::an_agent_that"
  change $M '        if row.account.kind != AccountKind::Subscription {
            return Payers::by_kind();' '        if row.account.has_no_plan() {
            return Payers::by_kind();'
  half "a key that the client names takes the settings out of sight" "$both=one payer hides the other" "a_stored_key_does_not_hide_the_key_of_the_settings=the stored key hides the one in the settings" "an_agent_that_was_started_on_another_payer_gets_its_letters=the message"
  only=cli::events
  change $E 'slice["held"] == true || asks || end' 'slice["held"] == true || (asks && false) || end'
  half "a late answer to an earlier slice ends the wait" "a_late_answer_to_an_earlier_slice_does_not_end_the_wait=ended without a word of the core" ;;
mend-halves-start)
  only="brought_back::changed_payer"
  gone=the_payer_of_the_start_is_another_one_once_it_was_gone
  beside=the_word_of_the_start_is_over_once_another_payer_came_beside_it
  change $B '        self.agreed.stay_in(&payers);
' ''
  half "the word stays though its payer was gone" "$gone=the key of the start came back"
  change $B '(self.over || !new.is_empty())' '!new.is_empty()'
  half "another payer beside it leaves the word" "$beside=the word of the start came back"
  change $B 'let just_read = (1..=LOOK_AGAIN_MS).contains(&(read.again_at - at));' 'let just_read = at < read.again_at;'
  half "a look counts until the clock is there again" "a_clock_that_was_set_back_keeps_no_old_payer=a letter on what was read before" ;;
session-halves)
  only=brought_back::lifted::the_word_ends
  a=the_word_ends_with_the_session
  b=the_word_ends_with_a_restart_of_adehq
  c=the_word_ends_where_adehq_brings_the_agent_back
  change $B '/// Until the settings are read again.' 'static SPOKEN: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
/// Until the settings are read again.'
  change $B 'read.keeps = read.over;' 'read.keeps = read.over && !SPOKEN.lock().unwrap().contains(terminal);'
  change $B '        read.word = Some(Word {' '        SPOKEN.lock().unwrap().insert(tab.id.clone());
        read.word = Some(Word {'
  half "the word is of the tab and not of the session" "$a=the word outlived its session" "$b=the word outlived its session" "$c=the word outlived its session"
  change $B 'agreed: agreed.unwrap_or_default(),' 'agreed: { let _ = agreed; Payers::default() },'
  half "the start is no word" "$a=the letter on the key of the start" "$b=the letter on the key of the start" ;;
lift-halves)
  only="lifted::the_letters_come lifted::the_word_is lifted::an_open_wait"
  once=the_letters_come_once_after_the_person_lets_the_agent_go_on
  plan=the_word_is_over_once_the_plan_has_paid_again
  payer=the_word_is_for_the_payer_that_the_person_was_shown
  open=an_open_wait_hands_over_all_in_order_after_the_press
  change $B '        read.over = false;
        read.keeps = false;' '        read.keeps = false;'
  half "the press lifts nothing" "$once=the message" "$plan=the message" "$payer=the message" "$open=what waited, after the press"
  only="lifted::the_word_is changed_payer::another_payer"
  change $M 'let known = self.settings == agreed.settings;' 'let known = self.settings == agreed.settings || agreed.settings.is_some();'
  change $B '        self.agreed.stay_in(&payers);
' ''
  half "the word is for every payer of the settings, and outlives the one it was for" "$payer=the word went over to another payer" "another_payer_than_the_one_from_the_start_keeps_the_letters=a letter on" "$plan=the word outlived the plan" ;;
round-halves)
  only="lifted::the_start_on lifted::a_stored_key lifted::a_payer_of changed_payer"
  change $B 'payers(service, &row, cwd).at_start()' 'payers(service, &row, cwd)'
  half "the start is a word for the key of the client too, as before the mend" "the_start_on_a_key_of_the_settings_is_no_word_for_the_one_of_the_client=the key of the client passed for the one of the settings"
  only=cli::
  change $E 'goes_on(&result, end, Instant::now(), looks, asks)' 'goes_on(&result, end, Instant::now(), looks, asks && false)'
  half "the command does not say that it named no end" "a_wait_ends_only_with_the_answer_to_the_slice_that_named_its_end=it ended on an answer that knew nothing of its end"
  ;;
silence-halves)
  only=brought_back::long_silence
  change $B 'now() - since >= LONG_SILENCE_MS)' 'now() - since >= LONG_SILENCE_MS - LONG_SILENCE_MS)'
  half "the half hour is taken out" "half_an_hour_of_silence_waits_for_the_person_until_the_client_answers=a row before the half hour is over" "a_silence_after_a_long_pause_begins_anew=the pause counted as silence" "the_press_ends_the_long_silence=the tab and the row name one wait" ;;
esac
exit "$failed"
