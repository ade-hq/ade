#!/usr/bin/env bash
# Probe for the mends of ADE-1063 and ADE-1067 after their outside rounds, on its own branch only.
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
    run --no-fail-fast --lib -- $all asked_before_the_line unnamed_token remembered:: asked_again signed_in_since dialogue billing_route
  done ;;
standing) run --no-fail-fast --lib -- $P::standing ;;
halves)
  only=$all
  Q=$C/accounts/claude_question.rs
  L=$C/pty/standing.rs
  change $L "Pays::Unasked => return Err(ask_first())," "Pays::Unasked => {}"
  half "nobody is asked before the line" "$asks=right: [\"account\"]" "$silent=waiting for limit_reset" "$minute=right: [\"account\"]" \
    "$line=right: [\"account\"]" "$stored=right: [\"account\"]" "$since=the look at the line" "$again=the look at the line" "$says=the questions before the line"
  change $L "row.file_id == self.folder && self.mark.is_still(&service.sign_in_mark(row))" "row.file_id == self.folder || self.mark.is_still(&service.sign_in_mark(row))"
  half "the sign-in is not looked at once more" "$since=the look that asks again" "$again=the look at the line, 1"
  change $L "Ok(again.then_some(Outcome::Unanswered))" "Ok(again.then_some(Outcome::Unanswered).filter(|_| false))"
  half "a sign-in that changes again is asked about at every look" "$again=waiting for limit_reset"
  change $Q ".is_some_and(|then| then.is_still(&self.sign_in_mark(row)))" ".is_some()"
  half "another sign-in since the answer does not count" "$minute=waiting for the decision about the line" "$since=waiting for the decision about the line" "$again=questions, 1"
  change $Q "        proofs.named_the_plan_lately(row)
            && (" "        false && ("
  half "an answer of this minute serves nobody" "$minute=a key since: false" "$since=0: questions before it"
  change $L "if let Some((Obstacle::SignInUnanswered, _)) = refused {" "if false {"
  half "silence is one more payer" "$silent=sign_in_unanswered"
  change $C/agents/standing.rs "Some(Outcome::Unanswered) => self.retry_at.is_none_or(|retry_at| at >= retry_at)," "Some(Outcome::Unanswered) => false,"
  half "a silent client is not asked again" "$silent=waiting for the decision about the line" "$again=waiting for the decision about the line"
  change $C/agents/standing.rs "Some(Outcome::Unanswered) => self.retry_at.is_none_or(|retry_at| at >= retry_at)," "Some(Outcome::Unanswered) => true,"
  half "a silent client is asked at every look" "$silent=not before the minute is over" "$again=waiting for two looks at the standing roles"
  change $Q "!signed_in || stored_at(row).is_none_or(|stored| stored <= given)" "true || signed_in || given == 0"
  half "a newer stored answer does not count over a remembered one" "$newer=remembered, stored, how much later, who pays"
  change $C/accounts/moves.rs "row.account.payer() == Payer::Token && !self.accounts.proofs.names_the_plan(row)" "row.account.payer() == Payer::Token"
  half "the plan that the client says does not count over a stored token" "$says=waiting for the decision about the line" "$plan=waiting for the decision about the line" "$newer=remembered, stored, how much later, who pays"
  change $Q "by_answer(named.map_or(at, |named| named.min(at)))" "by_answer(named.map_or(at, |named| named.max(at)))"
  half "numbers count as newer than a named key" "$numbers=after the numbers"
  change $Q "stored_at(row).is_none_or(|stored| stored < named.at)" "stored_at(row).is_none_or(|stored| stored <= named.at)"
  half "at the same time the milder answer counts" "$newer=remembered, stored, how much later, who pays" ;;
halves63)
  once=a_start_that_only_a_stored_token_refuses_asks_the_client_once
  session=a_new_session_that_only_a_stored_token_refuses_asks_the_client_once
  other=the_answer_for_one_start_serves_no_other
  two=one_start_puts_one_question_where_two_accounts_stand_so
  late=a_start_whose_time_is_over_puts_no_further_question
  only="$once $session $other $two $late a_sign_in_after_the_answer_stops numbers_that_nobody_has_read_do_not_keep"
  K=$C/pty/lifecycle/managed_plan/stored_token.rs
  change $K "    asked: bool,
" "    asked: bool,
    before: bool,
"
  change $K "        self.asked = true;" "        self.asked = std::mem::replace(&mut self.before, true);"
  half "a start asks twice" "$once=the questions of one start" "$session=the questions of one session" "$other=right: 1" "$two=: Token"
  change $K "if !self.asked && !self.late" "if !self.asked"
  half "the time of the start does not count" "$late=the account with the stored token" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
