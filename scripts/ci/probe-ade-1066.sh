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
charges)
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- brought_back::extra_charges
  done ;;
red)
  # The product of the commit with the cases alone, then each other value of their lists alone.
  X=$C/ipc/control/tests/account_plan/standing/brought_back/extra_charges.rs
  only=brought_back::extra_charges
  before() { git checkout -q f89c4860b8dccfd6d34747b88a61c7df267c6cea -- $C/accounts/moves.rs $C/pty; git reset -q; }
  due() { # <extra charges> <who names nobody> <stored sign-in>
    half "the product before the mend: $*" \
      "a_letter_comes_whatever_the_account_charges_extra=$1: the letter began no turn" \
      "an_open_wait_ends_whatever_the_account_charges_extra=waited in vain for the letter in the open wait, extra charges $1" \
      "the_answer_of_the_person_comes_whatever_the_account_charges_extra=waited in vain for the answer of the person, extra charges $1" \
      "another_payer_holds_whatever_the_account_charges_extra=api_key, extra charges $1" \
      "a_silent_client_there_holds_a_letter_with_its_line=$1: held without a line" \
      "a_silent_client_there_holds_an_open_wait_with_its_line=$1, a letter: held without a line" \
      "what_names_no_payer_is_a_silence_that_is_told=$2: held without a line" \
      "a_stored_sign_out_does_not_stand_in_for_the_client=waited in vain for the letter after a stored $3"
  }
  before; due unknown Nobody signed_out
  before
  change $X '["unknown", "possible", "none"]' '["possible", "none", "none"]'
  change $X '[Unnamed::Nobody, Unnamed::NoFolder]' '[Unnamed::NoFolder, Unnamed::Nobody]'
  change $X '["signed_out", "expired"]' '["expired", "signed_out"]'
  due possible NoFolder expired
  change $C/accounts/moves.rs 'Err(RouteFailure::GiveUp(_)) if self.payers(row, cwd, env).is_empty() => {' 'Err(RouteFailure::GiveUp(_)) if false => {'
  half "an answer without a payer counts as another one" "what_names_no_payer_is_a_silence_that_is_told=Nobody: held without a line" ;;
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
