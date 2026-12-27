#!/usr/bin/env bash
# Probe for who pays when a closed window is opened again (ADE-1004), on its own branch only.
set -uo pipefail
failed=0
broken=0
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
# half <what> <the cases that have to fall, and no other>
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- $only --nocapture; told
  local fell; fell=$(sed -n "/^failures:$/,\$p" run.log | grep -aE "^    [a-z_:]+$" | sed "s/.*:://" | sort -u)
  local due; due=$(printf "%s\n" "$@" | sort -u)
  if [ -n "$fell" ] && [ "$fell" = "$due" ]; then echo "HALF RED: exactly the named cases fell"; failed=0
  else echo "HALF PROVES NOTHING, fell:"; echo "$fell"; echo "due:"; echo "$due"; failed=1; broken=1; fi
  git checkout -q HEAD -- crates
}
told() { grep -aE "REFUSED" run.log | cut -c1-900; grep -aE "^(ClaudeCode|Codex|the person's press)" run.log | cut -c1-900; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
reopened)
  echo "=== THE CASES"; run --no-fail-fast --lib -- unpressed::reopened:: window_close:: notifications:: whole_run:: goes_on:: --nocapture; told
  grep -aE "a hidden payer:|the press that a close ended|the notices|the press beside the plan|three requests|a press on an agent of a silent" run.log | cut -c1-900 ;;
older-plan)
  run --no-fail-fast --lib -- account_plan:: ;;
older-rest)
  run --no-fail-fast --lib -- accounts:: window_close supervisor:: notifications:: recovery duty
  run --no-fail-fast --test conformance -- accounts_registry:: ;;
half-*)
  W=crates/ade-core/src/supervisor/window_close.rs
  R=crates/ade-core/src/pty/lifecycle/roles/window_close.rs
  T=crates/ade-core/src/store/window_close.rs
  only="unpressed::reopened::"
  both() { echo "$1_claude $1_codex"; }
  waits=$(both a_press_while_adehq_checks_waits_for_the_answer)
  mute=$(both a_press_that_the_client_does_not_answer_starts_nobody)
  key=$(both a_press_that_has_not_read_of_the_key_starts_nobody)
  hidden=$(both a_setting_that_hides_who_pays_is_named_and_starts_nobody_unread)
  silent=$(both a_press_on_a_silent_row_starts_at_once_and_asks_nobody)
  limits=$(both unknown_limits_and_a_lost_session_have_their_own_rows)
  hand=a_key_in_hand_at_the_persons_press_puts_no_row_back
  worse=a_press_that_has_read_of_a_key_starts_also_where_a_setting_hides_who_pays
  twice=a_repeated_request_and_a_second_press_start_the_agent_once
  bound=a_press_waits_for_half_a_minute_in_all
  close=a_close_ends_a_press_that_waits_and_keeps_its_agent
  case $PART in
  half-1)
    change $W "        let has_read = |due| args.payer_seen >= Some(due);" "        let has_read = |due| args.payer_seen >= Some(due);
        if !args.role_id.is_empty() {
            return Ok(None);
        }"
    half "every press is consent" $waits $mute $key $hidden $worse $hand $close $twice $bound
    change $W "                Heard::Payer => asked = true," "                Heard::Payer | Heard::Nothing => asked = true,"
    half "silence counts as a plan" $mute $bound ;;
  half-2)
    change $W "                if has_read(due) {" "                if has_read(due) || !reason.is_empty() {"
    half "a key or a hidden payer on the row is not told" $key $hidden $worse $hand
    change $T "    summary.sort_by_key(" "    summary.to_vec().sort_by_key("
    half "the rows stand in the order of the tabs" the_rows_begin_with_the_agent_that_needs_the_person
    change $W "limits_are_unknown(&refusal)" "(limits_are_unknown(&refusal) && false)"
    half "unknown limits are no reason" $limits ;;
  half-3)
    change $W "Known::Unasked if asked || silent && has_read(PayerSeen::Silent) =>" "Known::Unasked if asked || silent && args.payer_seen.is_none() =>"
    change $W "Heard::Nothing if has_read(PayerSeen::Silent) =>" "Heard::Nothing if args.payer_seen.is_none() =>"
    half "the silent row is no consent" $silent $mute an_agent_that_the_person_starts_meanwhile_is_not_started_again \
      a_key_named_after_the_persons_press_puts_no_row_back a_client_that_names_nobody_after_the_persons_press_puts_no_row_back \
      a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row
    change $R "                        RestoreOutcome::PayerHidden {
                            paid_elsewhere: named,
                        }" "                        RestoreOutcome::Unavailable { reason: None }"
    half "the hidden payer is no reason" $hidden $worse
    change $W "        Ok(if signed_out {
            Line::Stands(line)" "        Ok(if signed_out && false {
            Line::Stands(line)"
    half "an agent without a sign-in leaves the list" agents_without_a_sign_in_go_on_once_the_person_has_signed_in ;;
  half-4)
    only="unpressed::reopened::pressed::"
    change $W "args.payer_seen >= Some(due);" "args.payer_seen == Some(due);"
    half "a worse word that was read is no consent" $worse
    change $W "        if (store.lock().expect(\"store poisoned\")).is_taken_on(&entry.role_id)? {" "        if false && (store.lock().expect(\"store poisoned\")).is_taken_on(&entry.role_id)? {"
    change $R "            if entry.waits && store.is_taken_on(" "            if false && entry.waits && store.is_taken_on("
    half "nothing looks at an open handover" an_open_handover_keeps_the_old_session_down
    change $W "                    let refused = press_refused(\"key_pays\", &line);
                    settle(Line::Told(line))?;" "                    let refused = press_refused(\"key_pays\", &line);"
    half "the refused press leaves its row as it was" $waits
    only=$bound
    change $W "        if asks {
" "        if asks {
            let _ = self.ask_in_turn(store, account, entry);
        }
        if false {
"
    half "the question of a press has its own time on top" $bound
    only=a_press_while_adehq_checks_waits_for_the_answer_codex
    change $W "            (before, reopened.asking.insert(account.into()))" "            reopened.asking.insert(account.into());
            (before, true)"
    half "a press puts a question of its own beside" $only
    only=an_answer_that_still_reaches_the_store_of_a_stop_is_not_called_dropped
    change crates/ade-core/src/supervisor/mod.rs "            let _ = waited.await;" "            if !waited.await.unwrap_or(false) {
                service.trace(\"account.answer_dropped\");
            }"
    half "the drop is told before the store has closed" $only ;;
  half-bound)
    run --no-fail-fast --lib -- unpressed::reopened::pressed:: --nocapture; told
    ((failed)) && broken=1
    for round in 1 2 3; do echo "=== ROUND $round"; run --lib -- $bound --nocapture; told; grep -a "a press on an agent of a silent client" run.log | cut -c1-90; ((failed)) && broken=1; done
    only=$bound
    change $W "        if asks {
" "        if asks {
            let _ = self.ask_in_turn(store, account, entry);
        }
        if false {
"
    half "the question of a press has its own time on top" $bound
    grep -a "a press on an agent of a silent client" run.log | cut -c1-90 ;;
  half-5)
    change $T "            if !dismissed && !over {" "            if !dismissed && (!over || over) {"
    half "the row of a started agent stays in the summary" $waits $hidden $worse $hand $limits
    change $W "            Ok(true) => self.publish_reopened()," "            Ok(true) => {}"
    half "an open window does not hear that the row is over" $hidden $worse ;;
  esac ;;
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
  change ui/src/core/RoleTabHeader.tsx '    if (entry?.state === "payer_hidden") return "unknown" as const;' ''
  change ui/src/core/RoleTabHeader.tsx 'return entry?.reason === "key" ? ("key" as const) : undefined;' 'return undefined;'
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  echo "=== HALF the press does not say what was read"
  browser ui/e2e/reopened-agents.spec.ts -g "a hidden payer|a press refused for a key"
  if grep -qaE "^ +2 failed" run.log; then echo "HALF RED: both named cases fell"; else echo "HALF PROVES NOTHING"; failed=1; fi ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
((broken)) && failed=1
exit "$failed"
