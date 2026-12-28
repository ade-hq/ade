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
case $PART in red-*)
  if [ -z "${DRY:-}${CHECK:-}" ]; then CHECK=1 bash "$0" || { echo "an arm does not compile, none is run"; exit 1; }; fi ;;
esac
REVIEWED=3e97afb899f6a2e73f98233101c13b8c433d4881
C=crates/ade-core/src
B=$C/pty/brought_back.rs
M=$C/accounts/moves.rs
A=brought_back::persons_answer
back=a_silence_after_a_sign_out_brings_no_older_line_back
word=a_sign_out_ends_the_word_of_an_answer_that_waits
other=an_answer_with_an_old_line_takes_no_word_from_another
earlier=an_answer_beside_the_line_of_an_earlier_silence_waits_and_comes_once
known=a_sign_out_told_beside_another_payer_ends_what_was_known
hears=a_dialogue_hears_only_of_the_answer_given_beside_the_line
money="brought_back::signed_out::$back $A::$word $A::$other brought_back::signed_out_limits::$known"
L=brought_back::signed_out_limits
case $PART in
none)
  cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  for round in 1 2 3; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- "$L::$known" "$L::the_limits_are_read_anew"
  done ;;
red-five)
  only="brought_back::signed_out::$back $A::$word"
  change $B 'let signed_out = signed_out.or_else(|| self.signed_out.filter(|_| same.is_some()));' 'let _ = &same;'
  half "1 a silence takes the place of a sign-out" "$back=an old press lets it through" "$word=on an older word: the wait ended"
  only="$A::$other"
  change $B '            read.answers.insert(letter.into(), shown);' '            read.answers.retain(|_, line| *line == shown);
            read.answers.insert(letter.into(), shown);'
  half "2 an answer takes the words of the others away" "$other=waited in vain for Proposal: the answer beside the line"
  only="$L::$known"
  change $M 'if let PaysNow::Another(Some(why)) | PaysNow::Untold(Some(why)) = said {' 'if let PaysNow::Untold(Some(why)) = said {'
  half "3 another payer hides the sign-out" "$known=the person said unknown: old limits"
  only="$A::$earlier"
  change $B '**line == shown.id' '!line.is_empty() && !shown.id.is_empty()'
  half "4 any line counts as the present one" "$earlier=the person hears nothing of the wait"
  only="$A::$hears"
  change $B '    Uuid::parse_str(answer).ok()' '    // One letter goes, once, and it is not the answer.
    static ONLY: Mutex<Option<String>> = Mutex::new(None);
    let queued = store.role_queued_mail(&adapter.binding.role_id).ok()?;
    let mut only = ONLY.lock().ok()?;
    let id = only.get_or_insert(queued.first()?.id.clone());
    let goes = queued.iter().any(|one| one.id == *id) && !noticed.contains(id);
    (goes && id != answer).then(|| Uuid::parse_str(id).ok())?'
  half "5 one wrong letter goes in the place of the answer" "$hears=another letter went"
  # The old rule about the person s own none, taken out where the sign-in changes.
  only="$L::$known"
  change $C/accounts/extra_usage.rs 'if resets_person && self.person(account) == AccountOverage::None {' 'if resets_person && !resets_person && self.person(account) == AccountOverage::None {'
  half "6 the old none outlives the new sign-in" "$known=the person said none: {" ;;
prints)
  # What macOS shows of a sign-in, and Linux beside it.
  P=crates/ade-core/src/ipc/control/tests/account_plan/standing/brought_back
  change $P/lifted.rs '    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    is_told(&dialogue, 2).await;
    // On macOS' '    later(&core, 2 * MINUTE);
    some_looks().await;
    some_looks().await;
    println!("PRINT lifted: {} questions before the second letter exists", asked());
    letter(&core, &pair, &role);
    is_told(&dialogue, 2).await;
    println!("PRINT lifted: {} questions as the second letter came", asked());
    // On macOS'
  change $P/signed_out_limits.rs '    signs_in_anew(&pair, "{ }");
    answers(&vendor, Some("silent"));
    let before = asked_who(&vendor);' '    let mark = || {
        let row = store(&core).lock().unwrap().account(&pair.first.id).unwrap();
        core.service().sign_in_mark(&row.unwrap())
    };
    let then = mark();
    signs_in_anew(&pair, "{ }");
    println!("PRINT limits: the same mark after the sign-in: {}, {:?}", then == mark(), mark());
    answers(&vendor, Some("silent"));
    let before = asked_who(&vendor);'
  cargo test --locked -p ade-core $F --lib -- --nocapture brought_back::lifted::the_word_is_over_once $L::a_question_without_an_answer > run.log 2>&1 || failed=1
  grep -aE 'PRINT|^test result|FAILED|panicked|^error' run.log | cut -c1-600
  grep -aq 'PRINT lifted' run.log && grep -aq 'PRINT limits' run.log || { echo "a print is missing"; tail -30 run.log; failed=1; } ;;
esac
exit "$failed"
