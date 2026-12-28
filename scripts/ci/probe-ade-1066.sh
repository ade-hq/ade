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
  [ -n "${CHECK:-}" ] && { compiles; git checkout -q HEAD -- crates; return; }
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
REVIEWED=3e97afb899f6a2e73f98233101c13b8c433d4881
C=crates/ade-core/src
compiles() {
  if cargo check --locked -p ade-core $F --lib --profile test > run.log 2>&1; then echo "ARM COMPILES"
  else grep -aA8 -E '^error' run.log | head -60; echo "ARM DOES NOT COMPILE"; failed=1; fi
}
# The product of the reviewed head, with the cases of this one.
older() {
  git cat-file -e "$REVIEWED^{commit}" 2>/dev/null || git fetch -q --depth=1 origin "$REVIEWED" || exit 1
  git checkout -q "$REVIEWED" -- $C/pty/brought_back.rs $C/accounts/moves.rs $C/accounts/claude_question.rs || exit 1
  git reset -q
}
P=ipc::control::tests::account_plan
B=$C/pty/brought_back.rs
M=$C/accounts/moves.rs
Q=$C/accounts/claude_question.rs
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
if [ "$PART" = red-money ] && [ -z "${DRY:-}${CHECK:-}" ]; then
  CHECK=1 bash "$0" || { echo "an arm does not compile, none is run"; exit 1; }
fi
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1 ;;
red-money)
  A=brought_back::persons_answer
  L=brought_back::signed_out_limits
  word=a_sign_out_ends_the_word_of_an_answer_that_waits
  other=an_answer_with_an_old_line_takes_no_word_from_another
  known=a_sign_out_told_beside_another_payer_ends_what_was_known
  if [ -z "${DRY:-}${CHECK:-}" ]; then for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- $A::$word $A::$other $L::$known $L::a_question_without_an_answer brought_back::lifted::the_word_is_over
  done; fi
  only="$A::$word $A::$other $L::$known"
  older
  half "the product of the reviewed head" "$word=on an older word: the wait ended" "$other=the answer beside the line" "$known=old limits"
  only="$A::$word"
  change $B 'let signed_out = signed_out.or_else(|| self.signed_out.filter(|_| same.is_some()));' 'let _ = &same;'
  half "a silence takes the place of a sign-out" "$word=on an older word: the wait ended"
  only="$A::$other"
  change $B '            read.answers.insert(letter.into(), shown);' '            read.answers.retain(|_, line| *line == shown);
            read.answers.insert(letter.into(), shown);'
  half "an answer takes the words of the others away" "$other=waited in vain for Proposal: the answer beside the line"
  only="$L::$known"
  change $C/accounts/moves.rs 'if let PaysNow::Another(Some(why)) | PaysNow::Untold(Some(why)) = said {' 'if let PaysNow::Untold(Some(why)) = said {'
  half "another payer hides the sign-out" "$known=nobody: old limits" ;;
macos)
  cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  for round in 1 2; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back
  done ;;
core-unit|core-loopback)
  # Windows runs each build whole, as the gate does, and is judged by the same list of known reds.
  if [ "$PART" = core-unit ]; then bun run test:rust --no-fail-fast 2>&1 | tee core.log
  else bun run test:rust:loopback --no-fail-fast 2>&1 | tee core.log; fi
  CARGO_EXIT=${PIPESTATUS[0]} node --input-type=module <<'JS' || failed=1
import { readFileSync } from "node:fs";
import { linesOf, programsOf, readList, readProgram } from "./scripts/ci/windows-tests.mjs";
const { known, flaky } = readList(readFileSync("scripts/ci/windows/known-failures.txt", "utf8"));
const lines = linesOf(readFileSync("core.log", "utf8"));
const programs = programsOf(lines).map(readProgram);
const problems = programs.flatMap(({ problem }) => problem ?? []);
const reds = programs.flatMap(({ failures = [] }) => failures);
const named = programs.filter(({ rerun }) => rerun).length;
const counted = Number(lines.map((line) => line.match(/^error: (\d+) targets? failed:$/)).find(Boolean)?.[1] ?? 0);
const status = Number(process.env.CARGO_EXIT);
if (!programs.length || counted !== named || (status === 0) !== (named === 0))
  problems.push(`Cargo did not reach its end (exit code ${status}, ${counted} counted, ${named} named)`);
const fresh = reds.filter((name) => !known.has(name) && !flaky.has(name));
console.log(`CORE ${programs.length} programs, ${programs.reduce((sum, { passed = 0 }) => sum + passed, 0)} passed, ${reds.length} red, ${fresh.length} of them not in the list`);
for (const name of reds) console.log(fresh.includes(name) ? "NEW RED" : "known red", name);
for (const problem of problems) console.log("PROBLEM", problem);
process.exitCode = fresh.length || problems.length ? 1 : 0;
JS
  ;;
core-*)
  # The parts of quick.yml, every test in one of them.
  node scripts/ci/rust-tests.mjs "${PART#core-}" || failed=1 ;;
signed)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::signed_out --nocapture
  done ;;
answer)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::persons_answer --nocapture
  done ;;
letters)
  run --no-fail-fast --lib -- owner_pages tasks:: mail outcome wire:: ;;
red-answer)
  R=brought_back::persons_answer
  goes=an_answer_given_beside_the_line_goes_alone
  quiet=the_silence_is_known_also_where_nothing_waits
  without=an_answer_without_that_line_waits_and_comes_once
  more=an_answer_waits_where_more_than_a_silence_is_known
  only="$R::$goes $R::$quiet $R::$without $R::$more"
  git checkout -q bc6810a23f5fe4403cdfc8a1dc3c15fede63c1f6 -- $C/ipc/dispatch.rs $C/ipc/dispatch $C/pty $C/store/owner_pages.rs $C/supervisor/views.rs $C/tasks $C/wire; git reset -q
  half "the product before the answer" "$goes=one silence has one id" "$quiet=a quiet tab says nothing of it" "$without=the person hears nothing of the wait" "$more=Proposal, api_key: {"
  change $C/tasks/outcome.rs 'LetterWay::Open if answers && answer' 'LetterWay::Open if answers && !answers && answer'
  half "the reply is older than the word" "$goes=failed: Question: {"
  change $W 'let found = if held {' 'let found = if held && self.looks && !self.looks {'
  half "the wait brings the letters with it" "$goes=the answer beside the line"
  change $B '**line == shown.id' '!line.is_empty() && !shown.id.is_empty()'
  half "any line counts as read" "$without=the person hears nothing of the wait"
  change $B 'let shown = in_silence(service, row.as_ref().map(|(row, _)| row), process)?;' 'let shown = held(service, row.as_ref().map(|(row, _)| row), process, true)?;'
  half "the line of another payer lets it through" "$more=Proposal, api_key: {"
  change $B '.filter(|held| held.paid_elsewhere.is_none() && held.signed_out.is_none())' '.filter(|held| held.paid_elsewhere.is_none())'
  half "nobody signed in counts as a silence" "$more=more than a silence is known"
  change $B 'let silent = in_silence(service, row.as_ref(), &process).map(|held| held.id);' 'let silent = in_silence(service, row.as_ref(), &process).filter(|_| letters).map(|held| held.id);'
  half "the tab tells it only with a letter" "$quiet=a quiet tab says nothing of it"
  change $C/tasks/outcome.rs 'LetterWay::Kept(_) if answers => Some(outcome),' 'LetterWay::Kept(_) if answers && !answers => Some(outcome),'
  half "the person does not hear why it waits" "$more=Proposal, api_key: {" ;;
red-dialogue)
  only=brought_back::persons_answer::a_dialogue_hears
  hears=a_dialogue_hears_only_of_the_answer_given_beside_the_line
  change $C/pty/managed.rs 'let mail = if keeps && mail.is_some() {' 'let mail = if keeps && mail.is_none() {'
  half "the oldest letter goes in its place" "$hears=an answer without the line began a turn"
  change $B 'read.answers.insert(letter.into(), shown);' 'let _ = (letter, shown);'
  half "nobody notes what was read" "$hears=the message" ;;
red-tab)
  # The product of the commit before the lines, then one line of the mend at a time.
  R=brought_back::signed_out
  tab=the_tab_says_that_nobody_is_signed_in_until_somebody_is
  key=a_key_or_a_token_after_that_is_another_payer
  same=a_subscription_of_another_person_in_the_folder_goes_on
  press=a_press_at_the_silence_does_not_answer_for_nobody
  no=no_letter_is_delivered_before_a_sign_in_is_back
  word=a_word_for_the_silence_is_none_for_nobody
  limits=a_letter_waits_once_the_limits_say_that_nobody_is_signed_in
  check=a_letter_waits_once_the_check_says_that_nobody_is_signed_in
  only=$R::
  older="nobody: a turn began on an older word"
  git checkout -q 66a65c4f3d7fde26ec85a0928a05929ed80b1de0 -- $C/accounts $C/pty $C/wire; git reset -q
  half "the product before the lines" "$tab=nobody: the tab says" "$key=nobody: the scene" "$press=right: \"nobody\"" "$no=the scene" "$word=nobody: the word goes on" "$limits=$older" "$check=$older"
  change $M 'SignInState::Expired => Some(SignedOut::Expired),' 'SignInState::Expired => Some(SignedOut::Nobody),'
  half "an expired sign-in is told as nobody" "$tab=expired: the tab says" "$word=expired: the word goes on" "$limits=failed: expired: {" "$check=failed: expired: {"
  change $M 'let key = self.accounts.proofs.names_a_key(row) || row.account.payer() == Payer::Key;' 'let key = row.file_id != row.file_id;'
  half "the key that the client names is no payer" "$key=failed: api_key: {"
  change $M 'Ok(()) => PaysNow::Plan,' 'Ok(()) => PaysNow::Untold(None),'
  change $Q 'proofs.named_the_plan_lately(row)
            && (!is_over' 'proofs.named_the_plan_lately(row) && row.file_id != row.file_id
            && (!is_over'
  half "the plan is not taken for one" "$tab=waited in vain for the letter after the new sign-in, nobody" "$same=waited in vain for the letter on another subscription" "$no=waited in vain for the letter after the sign-in" "$word=waited in vain for the letter after the sign-in" "$limits=waited in vain for the letter on the plan" "$check=waited in vain for the letter on the plan"
  change $B 'format!("payer_unanswered:{generation}:{}{why}", self.since)' 'format!("payer_unanswered:{generation}:{}{}", self.since, &why[..0])'
  half "both lines have one id" "$press=a press for the silence" ;;
red-over)
  # Each road by which an older word of the plan could let a letter through.
  R=brought_back::signed_out
  limits=a_letter_waits_once_the_limits_say_that_nobody_is_signed_in
  check=a_letter_waits_once_the_check_says_that_nobody_is_signed_in
  lost=a_sign_in_lost_again_during_the_reading_loses_no_letter
  older="nobody: a turn began on an older word"
  only="$R::a_letter_waits brought_back::signed_out_limits::$lost"
  change $Q '(!is_over(row) && row.account.payer() == Payer::Plan || proofs' '(row.account.payer() == Payer::Plan || proofs'
  half "the word for the account goes on" "$limits=$older" "$lost=a turn began without a sign-in"
  only="$R::a_letter_waits"
  change $B '                    && !over_since(row, paid.asked_at)
' ''
  change $B '        claude_question::over_since,
' ''
  half "the word from the question goes on" "$limits=$older" "$check=$older" ;;
red-go)
  R=brought_back::signed_out
  no=no_letter_is_delivered_before_a_sign_in_is_back
  word=a_word_for_the_silence_is_none_for_nobody
  only="$R::$no $R::$word"
  git checkout -q 69d726c35d847563f72527d545a8352a47f1db0e -- $C/accounts $C/pty; git reset -q
  half "the product before the refused press" "$no=nobody: a press without a sign-in" "$word=nobody: the word goes on"
  change $B 'let mut goes_on = !nobody && ' 'let mut goes_on = (!nobody || true) && '
  half "the word lets the letter through" "$word=nobody: the word goes on"
  change $B 'Some(word) => !nobody && ' 'Some(word) => (!nobody || true) && '
  half "the tab does not say it" "$word=nobody: the word goes on"
  only=brought_back::extra_charges
  change $M 'Err(_) if !self.payers(row, cwd, env).is_empty() => PaysNow::Another,' 'Err(_) if true => PaysNow::Another,'
  half "an answer without a payer counts as another one" "what_names_no_payer_is_a_silence_that_is_told=Nobody: held without a line" ;;
red-limits)
  L=brought_back::signed_out_limits
  anew=the_limits_are_read_anew_before_the_first_letter_after_a_sign_out
  charges=the_extra_charges_of_another_subscription_are_known_before_the_letter
  none=a_letter_comes_once_where_the_new_limits_cannot_be_read
  lost=a_sign_in_lost_again_during_the_reading_loses_no_letter
  stop=a_stop_during_the_reading_wins
  only="$L::$anew $L::$charges $L::$none"
  git checkout -q 6ab8510314063ef4e4c73f11502ba2eca65b3f07 -- $C/accounts $C/pty; git reset -q
  half "the product before the reading" "$anew=right: \"signed_in\"" "$charges=the turn began first" "$none=right: \"unknown\""
  only="$L::$anew $L::$charges"
  change $M '            let _ = self.read_limits_beside_session(id);
' ''
  half "nothing is read anew" "$anew=nobody: the turn began first" "$charges=the turn began first"
  only="$L::$lost"
  change $M '.and_then(|row| signed_out(row.account.sign_in.state)) {
                return' '.and_then(|row| signed_out(row.account.sign_in.state)).filter(|_| false) {
                return'
  half "a sign-in that is lost again counts" "$lost=a turn began without a sign-in"
  only="$L::$stop"
  change $B 'renews.set(true);' 'renews.set(false);'
  half "the word counts before the reading is over" "$stop=a turn began before the numbers"
  good=a_question_without_an_answer_after_a_sign_out_holds_nothing_for_good
  only="$L::$none $L::$good"
  change $B 'self.set(false);' 'self.set(true);'
  half "its word never counts again" "$none=waited in vain for the letter without new limits" "$good=waited in vain for the letter after the silence" ;;
red-windows)
  # There adehq asks only who is signed in, so only the ordinary check clears what is stored.
  only=brought_back::signed_out_limits::the_limits_are_read_anew
  change $M 'let _ = self.check_sign_in(id, None);' ''
  half "the sign-in that is over is not stored" "the_limits_are_read_anew_before_the_first_letter_after_a_sign_out=nobody: old limits" ;;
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
wire)
  cargo test --locked -p ade-core $F --no-fail-fast --test '*' > run.log 2>&1 || failed=1
  grep -aE "^test result|^test .*FAILED$|^     Running" run.log
  if ((failed)); then grep -aA8 "panicked at" run.log | cut -c1-900 | head -160; fi ;;
neighbours)
  run --no-fail-fast --lib -- dispatch_wake undated notifications charge_recovery waits:: ;;
touched)
  run --no-fail-fast --lib -- cli::events account_plan::standing opencode dialogue mail_wake open_wait payer --skip brought_back ;;
silence-halves)
  only=brought_back::long_silence
  change $B 'now() - since >= LONG_SILENCE_MS)' 'now() - since >= LONG_SILENCE_MS - LONG_SILENCE_MS)'
  half "the half hour is taken out" "half_an_hour_of_silence_waits_for_the_person_until_the_client_answers=a row before the half hour is over" "a_silence_after_a_long_pause_begins_anew=the pause counted as silence" "the_press_ends_the_long_silence=the tab and the row name one wait" ;;
join-cases)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::changed_wait brought_back::long_silence
  done ;;
reds)
  run --no-fail-fast --lib -- standing::goes_on codex_binding team_dialogue stop_reasons ;;
join-halves)
  A=$C/agents/waits.rs
  count=the_notice_of_a_silence_counts_no_agent_at_its_limit
  long=a_long_silence_keeps_no_row_at_a_limit
  worker=the_limit_is_the_row_before_another_payer_until_it_ends
  single=a_single_agents_limit_is_the_row_at_once_before_another_payer
  kept='        let payer = payer_changed(tab).filter(|wait| wait.paid_elsewhere.is_some());
        return Ok(payer.map(Reading::from));'
  only=brought_back::long_silence
  change $B '.is_some_and(|wait| wait.id == silence.id)' '.is_some()'
  half "every silent tab counts, whatever its row" "$count=who is counted"
  only="brought_back::long_silence brought_back::changed_wait::the_limit_is"
  change $A '    if let Some((account, limit)) = store.undated_limit(tab.id, tab.generation)? {' '    if let Some(wait) = payer_changed(tab) {
        return Ok(Some(wait.into()));
    }
    if let Some((account, limit)) = store.undated_limit(tab.id, tab.generation)? {'
  half "another payer is the row before the limit" "$worker=the limit is not the row" "$count=who is counted" "$long=the silence keeps a row at the limit"
  only="brought_back::long_silence brought_back::changed_wait"
  change $A "$kept" '        return Ok(None);'
  half "the half hour has no row of the payer" "$worker=before the limit has a row" "$single=before the agent is idle"
  change $A "$kept" '        return Ok(payer_changed(tab).map(Reading::from));'
  half "a silence keeps its row too" "$long=the silence keeps a row at the limit" ;;
esac
exit "$failed"
