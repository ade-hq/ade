#!/usr/bin/env bash
# Probe for the answers to the outside rounds r7 to r9 (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
W=crates/ade-core/src/supervisor/window_close.rs
R=crates/ade-core/src/pty/lifecycle/roles.rs
C=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in/unpressed/reopened.rs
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
both() { echo "$1_claude=$2" "$1_codex=$2"; }
line=a_key_named_while_a_press_is_in_line_starts_nobody
beside=adehq_starts_nobody_beside_an_admitted_press
hidden=a_setting_that_hides_who_pays_while_a_press_is_in_line_starts_nobody
told='right: "conflict"'
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
reopened)
  run --no-fail-fast --lib -- unpressed::reopened:: window_close:: notifications:: whole_run:: goes_on:: ;;
again)
  # The cases of this round and the one that was red once, five times more.
  for round in 1 2 3 4 5; do
    echo "=== ROUND $round"
    run --no-fail-fast --lib -- in_line_starts_nobody $beside a_start_from_a_silent_row a_client_that_is_silent_after \
      agents_without_a_sign_in one_press_is_enough just_after_the_persons_press
  done ;;
older-plan)
  run --no-fail-fast --lib -- account_plan:: ;;
older-rest)
  run --no-fail-fast --lib -- accounts:: window_close supervisor:: notifications:: recovery duty
  run --no-fail-fast --test conformance -- accounts_registry:: ;;
half-1)
  only="in_line_starts_nobody $beside a_press_on_a_silent_row"
  change $R "pressed.look_again(store, account.map(|row| row.account_id.as_str()))?;" "let _ = (pressed, account);"
  half "no second look before the start" "${line}_claude=$told" "${line}_codex=$told" "$hidden=$told"
  only="a_start_from_a_silent_row just_after_the_persons_press a_press_on_a_silent_row"
  change $W "Some((opening, entry)) => self.settle_return(store, &opening, &entry, Line::None)?," "Some(_) => {}"
  half "the start leaves the row of a silent client" \
    "a_start_from_a_silent_row_ends_the_row_at_once=right: None" \
    "a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row=the row still waits for the client" ;;
half-2)
  only=a_client_that_is_silent_after
  silent="the row never says payer_silent"
  change $W "&& (line.outcome == signed_out" "&& (!checking && line.outcome == signed_out"
  half "a silent answer to a press leaves the row about the sign-in" \
    "a_client_that_is_silent_after_the_sign_in_is_named_by_a_press=$silent"
  change $W "return self.tell_silent_account(store, account, false);" "return Ok(());"
  half "a silent answer to adehq itself leaves the row about the sign-in" \
    "a_client_that_is_silent_after_the_sign_in_is_named_by_adehqs_own_question=$silent"
  only="$beside in_line_starts_nobody"
  change $W "if marks.pressed.contains(&own) {" "if false && marks.pressed.contains(&own) {"
  half "adehq's own look goes by no press" $(both $beside "try_recv().is_err()") \
    ;;
half-3)
  # The red of job 161136395276: adehq's own start takes a while from the launch to the stored outcome.
  only=agents_without_a_sign_in
  slow() { change $W "        #[cfg(test)]
        let held = self.wait_while_held(entry);" "        if self.is_returning(entry) {
            std::thread::sleep(Duration::from_millis(700));
        }
        #[cfg(test)]
        let held = self.wait_while_held(entry);"; }
  slow; [ -n "${DRY:-}" ] || run --no-fail-fast --lib -- $only
  change $C 'waits.is_shown_as(&mut owner, "continued").await;' 'assert_eq!(waits.line(&case.core).await, "continued");'
  half "the row is read before the outcome is stored" \
    'agents_without_a_sign_in_go_on_once_the_person_has_signed_in=left: "unavailable"' ;;
half-4)
  waits=a_press_while_adehq_checks_waits_for_the_answer
  only="$waits in_line_starts_nobody"
  change $W "Known::Key if seen < Some(PayerSeen::Key) => {" "Known::Key if false && seen < Some(PayerSeen::Key) => {"
  half "a key that is known is not told" "${line}_claude=$told" "${line}_codex=$told" "${waits}_claude=$told" "${waits}_codex=$told"
  change $W "Known::Hidden(paid_elsewhere) if seen < Some(PayerSeen::Unknown) => (" "Known::Hidden(paid_elsewhere) if false && seen < Some(PayerSeen::Unknown) => ("
  half "a hidden payer that is known is not told" "$hidden=$told"
  change $W "        self.settle_return(store, opening, entry, Line::Told(line))
            .map_err(|_| internal())?;
        Err(refused)" "        let _ = (opening, line);
        Err(refused)"
  half "the refused press leaves its row as it was" "${line}_claude=right: \"key\"" "${line}_codex=right: \"key\"" \
    "${waits}_claude=right: \"key\"" "${waits}_codex=right: \"key\"" "$hidden=right: \"payer_hidden\""
  only="a_press_on_a_silent_row"
  change $W "Known::Unasked if !asked && !(silent && has_read(PayerSeen::Silent)) => {}" "Known::Unasked if !asked && !(silent && args.payer_seen.is_none()) => {}"
  change $W "Heard::Nothing if has_read(PayerSeen::Silent) =>" "Heard::Nothing if args.payer_seen.is_none() =>"
  half "the silent row is no consent" "a_press_on_a_silent_row_starts_at_once_and_asks_nobody_claude=these agents stay down" \
    "a_press_on_a_silent_row_starts_at_once_and_asks_nobody_codex=these agents stay down" ;;
half-5)
  # adehq's own start ends the row at once, past the stop of the tests in settle_return: that stop is for
  # the outcome that comes after. The stop ends by itself here, or a case that falls would never end.
  only="the_look_at_the_rows_takes_no_agent_away a_start_from_a_silent_row"
  change $W "Some((_, entry)) if self.is_returning(&entry) => {}" "Some((opening, entry)) if self.is_returning(&entry) => {
                let ended = (store.lock().expect(\"store poisoned\")).settle_restore(&opening, &entry, None)?;
                if ended {
                    self.publish_reopened();
                }
            }"
  change $W "        while !self.released.load(Ordering::SeqCst) {" "        let until = Instant::now() + Duration::from_secs(20);
        while !self.released.load(Ordering::SeqCst) && Instant::now() < until {"
  half "adehq's own start ends the row too" \
    'the_look_at_the_rows_takes_no_agent_away_that_adehq_brings_back=right: Some("checking_payer")' ;;
page)
  echo "=== THE PAGE"; bun x vitest run --config ui/vite.config.ts src/data src/ipc src/core src/i18n src/accounts > run.log 2>&1 || failed=1
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "Tests |Test Files |^ *(×|FAIL)" | cut -c1-300
  browser() {
    bun run e2e:browser --project=webkit --project=chromium --retries=0 --reporter=list "$@" > run.log 2>&1; local status=$?; echo "exit $status"
    sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -120
    return $status
  }
  echo "=== THE BROWSER"; browser ui/e2e/reopened-agents.spec.ts || failed=1
  mkdir -p frames; find artifacts/browser -name 'ade-1004-*.png' -exec cp {} frames/ \;; ls frames
  change ui/src/core/RestoreSummary.tsx '<span class="settings-link-hint muted">{outcome(entry)}</span>' '<span class="settings-link-hint muted">{entry.state === "payer_hidden" ? text.payerHidden(entry.account_label) : outcome(entry)}</span>'
  [ -n "${DRY:-}" ] && exit 0
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  echo "=== HALF the summary keeps the general words"
  browser ui/e2e/reopened-agents.spec.ts -g "the summary names the"
  if grep -qaE "^ +2 failed" run.log && [ "$(sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE '^ +> +[0-9]+ [|]' | grep -acF 'expect(hint).toHaveText')" -ge 2 ]; then echo "HALF RED: both named cases fell on the words of the row"; else echo "HALF PROVES NOTHING"; failed=1; fi ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
