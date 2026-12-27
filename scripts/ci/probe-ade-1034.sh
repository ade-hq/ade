#!/usr/bin/env bash
# Probe for the last look at a named key (ADE-1034), on its own branch only.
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
L=$C/pty/lifecycle/roles.rs
k=a_key_before_the_last_look_holds
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1
  bun run types || failed=1
  CI=1 bun run test:ui src/accounts || failed=1 ;;
cases)
  for round in 1 2 3; do echo "=== ROUND $round"; run --no-fail-fast --lib -- last_look; done ;;
native) run --no-fail-fast --lib -- last_look ;;
beside) run --no-fail-fast --lib -- account_plan:: ;;
rest) run --no-fail-fast --lib -- --skip account_plan:: ;;
store)
  only=last_look
  w="the other look held it"
  change $L "&& let Some(held) = service.holds_for_key(&store, account)?" "&& let Some(held) = service.holds_for_key(&store, account)?.filter(|_| false)"
  half "no look at the store" \
    "${k}_a_relaunch_by_an_agent_claude=$w" "${k}_a_relaunch_by_an_agent_codex=$w" \
    "${k}_the_way_back_of_a_move_claude=$w" "${k}_the_way_back_of_a_move_codex=$w" \
    "${k}_a_recovery_claude=$w" "${k}_a_recovery_codex=$w" \
    "${k}_an_agent_of_a_reopened_window_claude=$w" "${k}_an_agent_of_a_reopened_window_codex=$w" \
    "${k}_a_new_session_after_a_stop=$w" "${k}_a_new_session_in_codex_after_a_stop=$w" "${k}_a_move_by_the_plan=$w" \
    "a_close_taken_back_starts_no_agent_where_a_key_is_named_claude=$w" \
    "a_close_taken_back_starts_no_agent_where_a_key_is_named_codex=$w" \
    "a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_claude=metered_target" \
    "a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_codex=metered_target" \
    "an_account_shows_when_its_client_named_the_plan_again_claude=$w" \
    "an_account_shows_when_its_client_named_the_plan_again_codex=$w" ;;
process)
  only=last_look
  c="core.launches.try_recv().is_err()"; x="codex.try_recv().is_err()"; m='right: "metered_target"'
  change $C/pty/lifecycle.rs "if let Some(held) = service.holds_for_key(&store, account)? {" "if let Some(held) = service.holds_for_key(&store, account)?.filter(|_| false) {"
  half "no look beside the process" \
    "${k}_a_relaunch_by_an_agent_claude=$m" "${k}_a_relaunch_by_an_agent_codex=$m" \
    "${k}_a_new_agent_of_an_agent_claude=$c" "${k}_a_new_agent_of_an_agent_codex=$x" \
    "${k}_the_way_back_of_a_move_claude=$c" "${k}_the_way_back_of_a_move_codex=$x" \
    "${k}_a_recovery_claude=waiting for recovery failed" "${k}_a_recovery_codex=waiting for recovery failed" \
    "${k}_an_agent_of_a_reopened_window_claude=$c" "${k}_an_agent_of_a_reopened_window_codex=$x" \
    "${k}_a_new_session_after_a_stop=$c" "${k}_a_new_session_in_codex_after_a_stop=$x" "${k}_a_move_by_the_plan=$c" "${k}_the_start_for_a_task=$c" "${k}_the_start_after_a_reset=waiting for recovery failed" \
    "a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_claude=$m" \
    "a_yes_to_an_unknown_payer_is_none_to_a_key_before_the_last_look_codex=$m" ;;
words)
  only=last_look
  c="core.launches.try_recv().is_err()"; x="codex.try_recv().is_err()"
  change $C/accounts/sign_in.rs "let AccountResult { account } = self.probe_sign_in(row, principal, After::Request)?;" "let AccountResult { account } = self.probe_sign_in(row, principal, After::Request)?; self.shows_a_key(&mut before);"
  half "what the account showed is taken after the check" "a_check_that_names_a_key_blames_no_settings_that_became_unreadable_meanwhile=the check had its answer"
  change $C/pty/lifecycle/handovers.rs "launch.pressed = (self.receipt.as_ref())
            .is_some_and(" "launch.pressed = (self.receipt.as_ref())
            .is_none_or("
  half "a new session that nobody asked for counts as pressed" "${k}_a_new_session_after_a_stop=$c" "${k}_a_new_session_in_codex_after_a_stop=$x"
  change $C/pty/lifecycle/moves.rs "self.by_person() && !rollback;" "!rollback;"
  half "a move by the plan counts as pressed" "${k}_a_move_by_the_plan=$c"
  change $L "launch.pressed = by_person;" "launch.pressed = by_person || core;"
  half "the core's own restart after a reset counts as pressed" "${k}_the_start_after_a_reset=waiting for recovery failed" ;;
shown)
  only=last_look
  change $C/pty/mod.rs "adapter = store.held_agent(&terminal.id, terminal.generation)?;" "adapter = None;"
  half "a tab without a record of its own does not say why" "${k}_a_new_session_after_a_stop=the tab does not say that a key held the agent"
  change $C/accounts/moves.rs "let Some(live) = (row.filter(|row| can_name_a_payer(&row.account)))" "let Some(live) = (row.filter(|_| true))"
  half "an account that the person pays for is held" "the_last_look_holds_no_agent_where_the_person_pays_claude=these agents stay down" "the_last_look_holds_no_agent_where_the_person_pays_codex=these agents stay down"
  change $C/accounts/mod.rs "if time(stored) < time(&again) {" "if time(stored) < time(&again) && false {"
  half "the newer check is not shown" "an_account_shows_when_its_client_named_the_plan_again_claude=does not show the newer check" "an_account_shows_when_its_client_named_the_plan_again_codex=does not show the newer check" "a_check_beside_unreadable_settings_says_so_after_the_plan_was_named_again=assertion failed: parse_time"
  change $C/accounts/sign_in.rs "self.shows_a_key(&mut before);" "let _ = &mut before;"
  half "the check compares what is shown with what is stored" "a_check_beside_unreadable_settings_says_so_after_the_plan_was_named_again=the reason is lost" ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
