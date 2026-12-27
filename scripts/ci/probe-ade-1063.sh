#!/usr/bin/env bash
# Probe for an answer that counts while the same sign-in is there (ADE-1063), on its own branch only.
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
once=a_start_that_only_a_stored_token_refuses_asks_the_client_once
session=a_new_session_that_only_a_stored_token_refuses_asks_the_client_once
other=the_answer_for_one_start_serves_no_other
two=one_start_puts_one_question_where_two_accounts_stand_so
more=where_more_than_the_token_refuses_nobody_is_asked
unread=numbers_that_nobody_has_read_do_not_keep_the_question_back
since=a_sign_in_after_the_answer_stops_the_start_that_it_was_given_for
late=a_start_whose_time_is_over_puts_no_further_question
next=an_answer_serves_the_next_agent_only_while_the_same_sign_in_is_there
read=a_payer_written_between_two_looks_is_no_token
all="$once $session $other $two $more $unread $since $late $next $read"
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1 ;;
cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- $all sign_in_mark unnamed_token goes_on:: a_lead_on_a_token
  done ;;
paid) run --no-fail-fast --lib -- $P::paid_sign_in ;;
standing) run --no-fail-fast --lib -- $P::standing ;;
# The rest of account_plan.
plan) run --no-fail-fast --lib -- $P --skip $P::paid_sign_in --skip $P::standing ;;
accounts) run --no-fail-fast --lib -- accounts:: supervisor:: pick:: ;;
# The test files of the crate: what the windows get is held there.
outer) run --no-fail-fast --test '*' ;;
halves)
  M=$C/pty/lifecycle/managed_plan
  only=$all
  change $M/stored_token.rs "if !self.asked && !self.late" "if false && !self.asked && !self.late"
  half "nobody is asked after the refusal" "$once=no_account" "$session=no_account" "$other=no_account" "$two=: Plan" "$unread=no_account" "$since=right: \"billing_unverified\""
  change $M/stored_token.rs "if !self.asked && !self.late" "if !self.late"
  half "a start asks again and again" "$once=the questions of one start" "$session=the questions of one session" "$other=right: 1" "$two=: Token"
  change $M/route.rs "asks_token.then_some(&mut token)" "None"
  half "a new session asks nobody" "$session=no_account"
  change $M/stored_token.rs "if !self.asked && !self.late" "if !self.asked"
  half "the time of the start does not count" "$late=the account with the stored token"
  change $M/stored_token.rs "&& reasons.all(|reason| reason == UNVERIFIED || unread_gate(reason))" "&& reasons.next().is_some()"
  half "whatever else refuses does not count" "$more=used up true"
  change $M/stored_token.rs "reason == UNVERIFIED || unread_gate(reason)" "reason == UNVERIFIED"
  half "numbers that nobody has read refuse" "$unread=no_account"
  change $M.rs "named.still_stands(service, store)?;" "let _ = named.still_stands(service, store);"
  half "another sign-in at the launch does not count" "$since=right: \"billing_unverified\""
  change $C/accounts/claude_question.rs "named.peek().is_some() && {" "false && named.peek().is_some() && {"
  half "another sign-in since the answer does not count" "$next=waiting for the end of the recovery"
  change $C/accounts/billing_route.rs "let says = claude_settings(fs, home, cwd, env);
    says.beside_a_token.is_ok() && says.any.is_err()" "claude_settings(fs, home, cwd, env).beside_a_token.is_ok() && claude_settings(fs, home, cwd, env).any.is_err()"
  half "the settings are read twice" "$read=right: false" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
