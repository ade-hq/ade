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
# tell <file> <the arm that throws the reason away>
tell() {
  python3 - "$1" "$2" <<'PY' || exit 1
import sys
name, old = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
new = old.replace("Err(_) => ", "Err(cause) => { eprintln!(\"REFUSED {} {cause:?}\", entry.title); ").rstrip(",") + " }"
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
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
w=crates/ade-core/src/supervisor/window_close.rs
# Says in the log where the mend's own road ran.
marks() {
  tell $w "Err(_) => RestoreOutcome::Unavailable { reason: None },"
  change $w "Ok(Returned::Waits) => return Ok(Line::Waits)," "Ok(Returned::Waits) => { eprintln!(\"ROAD {} waits for its client\", entry.title); return Ok(Line::Waits) }"
  change $w "let told = self.pty.ask_who_pays(self, store, first);" "let told = self.pty.ask_who_pays(self, store, first); eprintln!(\"ROAD asked once for {} agents, silent {}, refused {}\", waiting.len(), told.as_ref().is_err_and(no_answer), told.is_err());"
}
# half <what> <the cases that have to fall, and no other>
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture; told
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
cases)
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture; told ;;
older-lib)
  # Probe only: the older case looks once, and the client is asked first now. Both its assertions stay.
  change crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/own_stops/announced_reset/asked.rs '        let status = owner.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        assert_eq!(summary[0]["state"], "unavailable", "{summary}");' '        let until = Instant::now() + BOUND;
        let status = loop {
            let status = owner.req("core.status", json!({})).await;
            assert_no_launch(&core);
            if ok(&status)["restore_summary"][0]["state"] != "checking_payer" {
                break status;
            }
            assert!(Instant::now() < until, "still checking: {status}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let summary = &ok(&status)["restore_summary"];
        assert_eq!(summary[0]["state"], "unavailable", "{summary}");'
  run --no-fail-fast --lib -- window_close brought_back return_dispatch orderly_stop announced_reset unseen_payer unpressed paid_sign_in recovery duty ;;
older-bins)
  run --no-fail-fast --tests -- window_close window restore role_tabs close recovery ;;
page)
  bun x vitest run --config ui/vite.config.ts src/data src/ipc src/core src/i18n || failed=1 ;;
why-base|why-mend)
  s=crates/ade-core/src
  if [ $PART = why-base ]; then
    git checkout -q 244c95d0a320639b6ea11ccbd14ca017f5e9b357 -- $s/pty/lifecycle/roles/window_close.rs $s/store/window_close.rs $s/supervisor || exit 1
  fi
  tell $s/supervisor/window_close.rs "Err(_) => RestoreOutcome::Unavailable { reason: None },"
  git diff HEAD --stat -- crates | tail -8
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture --test-threads 2; told ;;
new-base)
  s=crates/ade-core/src
  git checkout -q 244c95d0a320639b6ea11ccbd14ca017f5e9b357 -- $s/pty/lifecycle/roles/window_close.rs $s/store/window_close.rs $s/supervisor || exit 1
  printf '\n#[cfg(test)]\nimpl Service {\n    pub(crate) fn age_reopened(&self, _: i64) {}\n}\n' >> $w
  run --no-fail-fast --lib -- unpressed::reopened:: the_restore_of_the_window_looks an_agent_that_the_close_finds --nocapture; told; grep -aE "open after" run.log ;;
new-mend)
  marks
  echo "=== one case after another, the road beside its case"
  cargo test --locked -p ade-core $F --lib -- unpressed::reopened:: the_restore_of_the_window_looks an_agent_that_the_close_finds --nocapture --test-threads 1 > run.log 2>&1 || failed=1
  grep -aE "^error|^test |ROAD|REFUSED|^(ClaudeCode|Codex|one account|one of two)|panicked at|^waiting for|^these agents|^nobody waits" run.log | sed 's/ipc::control::tests::account_plan:://g' | cut -c1-400 ;;
road)
  marks
  echo "=== one case after another, the road beside its case"
  cargo test --locked -p ade-core $F --lib -- unpressed::reopened:: --nocapture --test-threads 1 > run.log 2>&1 || failed=1
  grep -aE "^error|^test |ROAD|REFUSED|^(ClaudeCode|Codex|the person)|panicked at|^waiting for|^these agents|^nobody waits" run.log | sed 's/ipc::control::tests::account_plan::paid_sign_in::unpressed:://g' | cut -c1-600 ;;
old-base|old-mend)
  if [ $PART = old-base ]; then
    s=crates/ade-core/src
    git checkout -q 244c95d0a320639b6ea11ccbd14ca017f5e9b357 -- $s/pty/lifecycle/roles/window_close.rs $s/store/window_close.rs $s/supervisor || exit 1
  else marks; fi
  git diff HEAD --stat -- crates | tail -6
  for n in 1 2 3 4 5; do
    run --no-fail-fast --lib -- the_restore_of_the_window_looks_as_strictly_as_before an_agent_that_the_close_finds a_second_close_while --nocapture; grep -aE "ROAD|REFUSED" run.log | cut -c1-300
  done ;;
halves)
  R=crates/ade-core/src/pty/lifecycle/roles/window_close.rs
  long="a_client_that_is_silent_for_long_is_named_and_asked_on_claude a_client_that_is_silent_for_long_is_named_and_asked_on_codex"
  D=crates/ade-core/src/store/window_close.rs
  change $R "if let Some(named) = paid_elsewhere(service, &account, session, cwd) {" "if let Some(named) = paid_elsewhere(service, &account, session, cwd).filter(|_| service.accounts.proofs.names_a_key(&account)) {"
  half "the settings of the project are not read" a_key_in_one_project_holds_only_the_agents_of_that_project the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_claude
  change $D "let (mut summary, _) = self.running_summary()?;" "let (mut summary, _) = self.running_summary()?; if self.restore_summary()?.is_none() { return Ok(false); }"
  half "a dismissed summary hides the silence" a_dismissed_row_comes_back_once_when_its_client_stays_silent
  change $D "let (mut summary, dismissed) = self.running_summary()?;" "let (mut summary, dismissed) = self.running_summary()?; if dismissed { summary.clear(); }"
  half "an outcome after a dismissal drops who waits" an_outcome_after_a_dismissal_loses_no_agent_that_still_waits
  change $w "if now() - since >= SILENT_AFTER_MS" "if false && now() - since >= SILENT_AFTER_MS"
  half "a client that stays silent is never named" $long
  change $w "if std::mem::replace(&mut reopened.noticed, true) {" "if false && std::mem::replace(&mut reopened.noticed, true) {"
  half "the notice goes out again" $long
  change $w "        for entry in list.iter().flat_map(|list| &list.roles) {
            // The list" "        self.notice_reopened(store);
        for entry in list.iter().flat_map(|list| &list.roles) {
            // The list"
  half "the notice waits for nobody" $long one_notice_tells_of_all_the_agents_once_each_is_settled ;;
measure-base|measure-mend)
  T=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in
  if [ $PART = measure-base ]; then
    # 967's head, without ADE-1004. Only the fake client that can hang comes from the change.
    git checkout -q 69fb46a0cfbf97cd6100f611ba43335455eecd04 -- crates || exit 1
    git checkout -q HEAD -- $T.rs || exit 1
  fi
  echo 'mod measure;' >> $T/unpressed.rs
  cp scripts/ci/ade-1004-measure.rs $T/unpressed/measure.rs
  git status --short | head -20
  for n in 1 2 3; do run --lib -- unpressed::measure:: --nocapture; grep -aE "^MEASURED" run.log; done ;;
reopened)
  echo "=== THE CASES"; run --no-fail-fast --lib -- unpressed::reopened:: window_close:: notifications:: whole_run:: --nocapture; told
  grep -aE "closed and open again|the store is closed|the core has ended|open after" run.log ;;
stop-halves-1)
  R=crates/ade-core/src/pty/lifecycle/roles/window_close.rs
  D=crates/ade-core/src/store/window_close.rs
  told_by="the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays"
  change $R "named.is_key().then_some(UnavailableReason::Key)" "(false && named.is_key()).then_some(UnavailableReason::Key)"
  half "the row does not name the key" ${told_by}_claude ${told_by}_codex a_core_that_dies_in_the_stop_loses_no_agent_of_the_list
  change $D "list.opening.as_deref() == Some(opening)" "!opening.is_empty()"
  half "an answer goes into the list of the next close" an_answer_during_the_next_close_leaves_its_list_alone
  change $D "            stands
                || " "            stands || true
                || "
  half "a key in hand puts a row back" a_key_in_hand_at_the_persons_press_puts_no_row_back
  change $D "            stands
                || " "            stands || true
                || "
  change $D "if list.roles.len() == waited {" "if false && list.roles.len() == waited {"
  half "any late key puts a row back" a_key_in_hand_at_the_persons_press_puts_no_row_back a_key_named_after_the_persons_press_puts_no_row_back
  change $w "&& !self.is_returning(entry)" "&& (true || !self.is_returning(entry))"
  half "the look at the rows takes away whom adehq starts" the_look_at_the_rows_takes_no_agent_away_that_adehq_brings_back ;;
stop-halves-2)
  A=crates/ade-core/src/accounts
  change $A/whole_run.rs "if may_cut && (heeds.stops)() {" "if false && may_cut && (heeds.stops)() {"
  half "a status after a proof is waited for" a_close_waits_for_no_client_that_hangs_claude an_outcome_after_a_dismissal_loses_no_agent_that_still_waits
  change $A/claude_question.rs "version_at_least(&version, STATUS_RENEWS_NOTHING)" "version_at_least(&version, (2, 1, 0))"
  half "an older version is cut off too" a_close_cuts_off_no_status_of_a_version_that_renews
  change $A/whole_run.rs "if !left.is_zero() && !folders.stops() => {}" "if !left.is_zero() => {}"
  half "the wait for an answer goes on after the stop" a_close_waits_only_for_the_process_of_a_client_that_can_renew a_close_waits_only_for_the_process_beside_an_introduced_client a_close_cuts_off_no_status_of_a_version_that_renews an_opening_within_the_last_half_minute_brings_each_agent_back_once
  change $A/codex.rs "Err(mpsc::RecvTimeoutError::Timeout) if !stops() => {}" "Err(mpsc::RecvTimeoutError::Timeout) => {}"
  half "Codex is not cut off" a_close_waits_for_no_client_that_hangs_codex ;;
older-plan)
  run --no-fail-fast --lib -- account_plan:: ;;
older-rest)
  run --no-fail-fast --lib -- accounts:: window_close supervisor:: notifications:: recovery duty
  run --no-fail-fast --test conformance -- accounts_registry:: ;;
window-halves)
  S=crates/ade-core/src/store/mod.rs
  only="a_close_waits_only_for_the_process_of_a_client_that_can_renew a_close_waits_only_for_the_process_beside_an_introduced_client a_close_cuts_off_no_status_of_a_version_that_renews an_opening_within_the_last_half_minute_brings_each_agent_back_once"
  change $S "let _ = self.0.set_phase(InstancePhase::Closed);" "let _ = &self.0;"
  half "nobody hears that the store is closed" $only
  change crates/ade-core/src/supervisor/mod.rs "folders.wait_idle(left)" "folders.wait_idle(left.min(Duration::ZERO))"
  half "the core goes without its last client" $only
  change $w "        // the list. Preparation still records the owner's explicit stop request.
        list.committed = true;" "        // the list. Preparation still records the owner's explicit stop request.
        list.committed = false;"
  half "only the end of an ordered stop makes the list count" a_core_that_dies_in_the_stop_loses_no_agent_of_the_list ;;
window-app)
  B=app/src-tauri/src/bridge.rs
  app() {
    cargo test --locked -p ade-desktop bridge::tests > run.log 2>&1; local status=$?; echo "exit $status"
    grep -aA14 -E '^error(\[|: could not compile)' run.log | head -80
    grep -aE "^test result|^test .*(ok|FAILED)$" run.log
    return $status
  }
  # app_half <what> <the case that has to fall>
  app_half() {
    echo "=== HALF $1"; git diff -U0 -- app | grep -a "^[-+@]"
    app
    if [ "$(grep -acE '^test .*FAILED$' run.log)" = 1 ] && grep -aqE "^test .*$2 .*FAILED$" run.log; then echo "HALF RED: exactly the named case fell"; else echo "HALF PROVES NOTHING"; broken=1; fi
    git checkout -q HEAD -- app
  }
  echo "=== THE CASES"; app || failed=1
  change $B "if matches!(phase(), Ok(Some(InstancePhase::Closed)))" "if matches!(phase(), Ok(Some(InstancePhase::Stopping)))"
  app_half "the window goes before the store is closed" the_window_goes_once_the_store_is_closed_and_not_before
  change $B "if !phase.is_some_and(InstancePhase::is_stopping) {" "if !phase.is_some_and(|phase| phase == InstancePhase::Stopping) {"
  app_half "a core that has closed its store counts as one that runs" a_start_tells_of_the_previous_core_only_after_its_bound
  echo "=== THE WHOLE APP"; cargo test --locked -p ade-desktop > run.log 2>&1 || failed=1
  grep -aE "^error|^test result|^test .*FAILED$" run.log ;;
window-older)
  run --no-fail-fast --lib -- store:: supervisor:: installer desktop_daily window_close orderly_stop
  run --no-fail-fast --test service
  cargo test --locked -p ade-platform --no-fail-fast > run.log 2>&1 || failed=1
  grep -aE "^error|^test result|^test .*FAILED$|^     Running" run.log ;;
late-1)
  R=crates/ade-core/src/pty/lifecycle/roles/window_close.rs
  D=crates/ade-core/src/store/window_close.rs
  J="if row.is_none_or(|row| row.generation != entry.generation) {
            return self.restore_from_close(store, entry, Payer::Unasked);"
  # The store settles an agent that is no longer on the list, also when nobody is left on it.
  no_list() {
    change $D "        let Some(mut list) = self.restore_list()?.filter(of_this) else {
            return Ok(false);
        };" "        let mut list = match self.restore_list()? {
            Some(list) if !of_this(&list) => return Ok(false),
            Some(list) => list,
            None => RestoreList { tabs: Vec::new(), roles: Vec::new(), committed: true, opening: None },
        };"
    change $D "if list.roles.len() == waited {" "if false && list.roles.len() == waited {"
  }
  no_look() { change $w "$J" "if false && row.is_none_or(|row| row.generation != entry.generation) {
            return self.restore_from_close(store, entry, Payer::Unasked);"; }
  # After a late key adehq looks at the agent once more, and the list no longer has it: both off.
  change $R "            if row.id == entry.terminal_id
                && row.generation > entry.generation" "            if payer != Payer::Plan && row.id == entry.terminal_id
                && row.generation > entry.generation"
  change $R "if entry.waits && row.id == entry.terminal_id && row.generation > entry.generation {" "if payer != Payer::Plan && entry.waits && row.id == entry.terminal_id && row.generation > entry.generation {"
  no_list
  half "a late key looks neither at the agent nor at the list" a_key_named_after_the_persons_press_puts_no_row_back
  # The same for a client that names nobody: the look is the one before the row that it stays down.
  no_look; no_list
  half "a late word that nobody is signed in looks neither at the agent nor at the list" a_client_that_names_nobody_after_the_persons_press_puts_no_row_back a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row
  # The mend alone: before the next look at the rows the agent is still on the list.
  no_look
  half "no look at the agent before the row that it stays down" a_client_that_names_nobody_just_after_the_persons_press_leaves_no_row
  # The key in hand: the store knows by the reason that the line tells of the time before the press.
  change $R "named.is_key().then_some(UnavailableReason::Key)" "(false && named.is_key()).then_some(UnavailableReason::Key)"
  half "the row does not name the key" the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_claude the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_codex a_core_that_dies_in_the_stop_loses_no_agent_of_the_list a_key_in_hand_at_the_persons_press_puts_no_row_back ;;
late-2)
  long="a_client_that_is_silent_for_long_is_named_and_asked_on_claude a_client_that_is_silent_for_long_is_named_and_asked_on_codex"
  # Both dismissal cases wait for the row that names the silent client.
  change $w "if now() - since >= SILENT_AFTER_MS" "if false && now() - since >= SILENT_AFTER_MS"
  half "a client that stays silent is never named" $long a_dismissed_row_comes_back_once_when_its_client_stays_silent an_outcome_after_a_dismissal_loses_no_agent_that_still_waits
  # The one notice is spent at the opening, so the dismissal case never gets the one it waits for.
  change $w "        for entry in list.iter().flat_map(|list| &list.roles) {
            // The list" "        self.notice_reopened(store);
        for entry in list.iter().flat_map(|list| &list.roles) {
            // The list"
  half "the notice waits for nobody" $long one_notice_tells_of_all_the_agents_once_each_is_settled a_dismissed_row_comes_back_once_when_its_client_stays_silent
  # The case of the next close asks first that the list of that close counts already.
  change $w "        // the list. Preparation still records the owner's explicit stop request.
        list.committed = true;" "        // the list. Preparation still records the owner's explicit stop request.
        list.committed = false;"
  half "only the end of an ordered stop makes the list count" a_core_that_dies_in_the_stop_loses_no_agent_of_the_list an_answer_during_the_next_close_leaves_its_list_alone ;;
frames)
  s=ui/e2e/start-reason.spec.ts
  browser() {
    bun run e2e:browser --project=webkit --retries=0 --reporter=list $s "$@" > run.log 2>&1; local status=$?; echo "exit $status"
    sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -80
    return $status
  }
  bun x vitest run --config ui/vite.config.ts src/core src/i18n src/data || failed=1
  echo "=== THE CASE AND THE OLDER ONES"; browser || failed=1
  mkdir -p frames
  find artifacts/browser -name 'ade-507-closing-ru-1200.png' -exec cp {} frames/ \;
  echo "=== THE FRAMES"
  # picture <language> <width> <height>
  picture() {
    change $s 'await page.setViewportSize({ width: 1200, height: 900 });' "await page.setViewportSize({ width: $2, height: $3 });"
    change $s 'await frame(page, info, "closing", "ru", 1200);' "await frame(page, info, \"closing\", \"$1\", $2);"
    if [ $1 = en ]; then
      change $s 'lang: "ru", failure: previousCore' 'lang: "en", failure: previousCore'
      change $s 'adehq ещё закрывается после прошлого запуска.Это займёт до минуты, потом он откроется сам.' 'adehq is still closing from the last time.This takes up to a minute, then it opens by itself.'
    fi
    browser -g "still closes from" || failed=1
    find artifacts/browser -name 'ade-507-closing-*.png' -exec cp {} frames/ \;
    git checkout -q HEAD -- ui
  }
  picture ru 390 844
  picture ru 800 600
  picture en 800 600
  ls frames; [ "$(ls frames | wc -l)" = 4 ] || failed=1
  c=ui/src/data/core-source.ts
  # ui_half <what>: the two cases of the last minute fall, and no other.
  ui_half() {
    echo "=== HALF $1"; git diff -U0 -- ui | grep -a "^[-+@]"
    bun x vitest run --config ui/vite.config.ts src/data/start-reason.test.ts > run.log 2>&1
    sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "Tests |^ *(×|FAIL)" | cut -c1-300
    if sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aqE "Tests +$2 failed"; then echo "HALF RED: $2 fell"; else echo "HALF PROVES NOTHING"; failed=1; fi
    git checkout -q HEAD -- ui
  }
  change $c 'if (cause === "previous_core") previous ??= Date.now();' 'if (cause === "previous_core") previous = undefined;'
  ui_half "the wait is told as a problem at once" 2
  change $c 'Date.now() - previous < PREVIOUS_CORE_MS' 'Date.now() >= previous'
  ui_half "the wait is never told as a problem" 1 ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
((broken)) && failed=1
exit "$failed"
