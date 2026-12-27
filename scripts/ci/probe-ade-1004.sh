#!/usr/bin/env bash
# Probe for who pays when a closed window is opened again (ADE-1004), on its own branch only.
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
  tell $w "Err(_) => RestoreOutcome::Unavailable,"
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
  else echo "HALF PROVES NOTHING, fell:"; echo "$fell"; echo "due:"; echo "$due"; failed=1; fi
}
told() { grep -aE "REFUSED" run.log | cut -c1-900; grep -aE "^(ClaudeCode|Codex|the person's press)" run.log | cut -c1-900; }
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture; told ;;
older-lib)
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
  tell $s/supervisor/window_close.rs "Err(_) => RestoreOutcome::Unavailable,"
  git diff HEAD --stat -- crates | tail -8
  run --no-fail-fast --lib -- unpressed::reopened:: --nocapture --test-threads 2; told ;;
new-base)
  s=crates/ade-core/src
  git checkout -q 244c95d0a320639b6ea11ccbd14ca017f5e9b357 -- $s/pty/lifecycle/roles/window_close.rs $s/store/window_close.rs $s/supervisor || exit 1
  printf '\n#[cfg(test)]\nimpl Service {\n    pub(crate) fn age_reopened(&self, _: i64) {}\n}\n' >> $w
  run --no-fail-fast --lib -- unpressed::reopened:: the_restore_of_the_window_looks an_agent_that_the_close_finds --nocapture; told; grep -aE "open after" run.log ;;
new-mend)
  marks
  run --no-fail-fast --lib -- unpressed::reopened:: the_restore_of_the_window_looks an_agent_that_the_close_finds --nocapture --test-threads 2
  told; grep -aE "ROAD|open after|one account" run.log | cut -c1-300 ;;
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
half-each)
  change $w "let told = self.pty.ask_who_pays(self, store, first);" "let mut told = self.pty.ask_who_pays(self, store, first); for one in &waiting[1..] { told = self.pty.ask_who_pays(self, store, one); }"
  half "one question for each agent" the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_{claude,codex} ;;
half-silent)
  change $w "if told.as_ref().is_err_and(no_answer) {" "if false && told.as_ref().is_err_and(no_answer) {"
  half "a silent client gives the agents up" the_agents_wait_for_a_client_that_gives_no_answer_yet_{claude,codex} an_agent_that_the_person_starts_meanwhile_is_not_started_again a_second_close_while_the_agents_wait_loses_none_of_them_{claude,codex} ;;
half-second)
  change crates/ade-core/src/pty/lifecycle/roles/window_close.rs "role in earlier.roles.into_iter().filter(|role| role.waits)" "role in earlier.roles.into_iter().filter(|_| false)"
  half "a second close forgets who waits" a_second_close_while_the_agents_wait_loses_none_of_them_{claude,codex} ;;
half-project)
  change crates/ade-core/src/pty/lifecycle/roles/window_close.rs "if paid_elsewhere(service, &account, session, cwd).is_some() {" "if false && paid_elsewhere(service, &account, session, cwd).is_some() {"
  half "the settings of the project are not read" the_agents_of_a_reopened_window_go_on_only_where_the_plan_pays_claude ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
