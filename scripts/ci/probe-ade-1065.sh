#!/usr/bin/env bash
# Probe for a token that no settings name (ADE-1065), on its own branch only.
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
back=an_ended_agent_comes_back_on_its_own_token_only_where_the_client_names_it
reset=a_reset_sends_an_agent_on_where_a_token_of_a_subscription_pays
time=by_the_time_nobody_goes_on_where_no_settings_name_the_token
own=a_token_carries_the_agents_own_session_on_and_brings_no_agent_there
starts=a_lead_starts_nobody_on_a_token_that_no_settings_name
unread=an_agent_starts_nobody_on_its_account_where_only_the_client_knows_of_the_token
named=a_lead_that_names_an_account_by_a_token_that_no_settings_name_asks_the_person
again=a_stored_token_asks_nobody_once_the_client_names_the_plan
task=a_task_asks_the_person_where_no_settings_name_the_token
line=a_reset_writes_no_line_to_a_dialogue_where_no_settings_name_the_token
stored=a_reset_writes_no_line_to_a_dialogue_where_only_the_stored_word_says_token
plan=a_reset_writes_the_line_to_a_dialogue_whose_client_names_the_plan_beside_a_stored_token
silent=a_silent_client_leaves_the_reason_of_the_account_where_no_settings_name_the_token
all="$back $reset $time $own $starts $unread $named $again $task $line $stored $plan $silent"
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1
  CI=1 bun run test:ui src/waiting src/accounts || failed=1 ;;
# The new cases and the old ones that this card changes.
cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- $all by_the_time_an_agent_goes_on a_reset_sends_an_agent_on_where a_reset_writes_the_line_to_a_dialogue_where \
      a_lead_on_a_token an_agent_starts_on_its_account_without_a_number an_agent_that_names_its_own_account_with_a_token \
      an_account_by_a_token an_account_nobody_answered_for a_task_takes_a_resting_role_up_again a_refused_start_says_who_can_start
  done ;;
paid) run --no-fail-fast --lib -- $P::paid_sign_in ;;
standing) run --no-fail-fast --lib -- $P::standing ;;
# The rest of account_plan.
plan) run --no-fail-fast --lib -- $P --skip $P::paid_sign_in --skip $P::standing ;;
accounts) run --no-fail-fast --lib -- accounts:: supervisor:: pick:: ;;
# The test files of the crate: what the windows get is held there.
outer) run --no-fail-fast --test '*' ;;
halves)
  route='&& names_a_token(row, &live)
                    && self.token_in_settings(row, cwd, env) => {}'
  only=$all
  change $C/accounts/moves.rs "$route" '&& names_a_token(row, &live) => {}'
  half "a start of the agent's own session does not look at the settings" "$back=waiting for recovery failed" \
    "$reset=waiting for metered" "$time=, stored true" "$own=\"code\":\"approval_required\""
  only="$starts $unread $silent"
  change $C/accounts/moves.rs "            && shown(Whose::Any).is_err()
" ""
  half "every account counts as one whose settings name the token" "$starts=right: \"no_account\"" "$unread=first: {" "$silent=\"reason\":\"sign_in_unanswered\""
  only=$all
  change $C/accounts/moves.rs "self.signed_in_by_token(row) && !self.token_in_settings(row, cwd, env)" "false"
  half "what adehq reads by itself does not know of the token" "$reset=right: Object {\"kind\"" "$named=approval_required" \
    "$task=right: (\"queued\"" "$line=right: [\"account\"]" "$stored=right: [\"account\"]"
  change $C/accounts/moves.rs "Some(live) => names_a_token(row, &live)," "Some(_) => false,"
  half "the client's last word is not heard" "$reset=right: Object {\"kind\"" "$named=approval_required" "$task=right: (\"queued\"" \
    "$line=right: [\"account\"]"
  change $C/accounts/moves.rs "row.account.payer() == Payer::Token && !self" "false && !self"
  half "what is stored is not looked at" "$stored=right: [\"account\"]"
  change $C/accounts/moves.rs "&& !self.accounts.proofs.names_the_plan(row)" ""
  half "the plan that the client names does not count" "$again=approval_required" "$plan=waiting for the decision about the line" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
