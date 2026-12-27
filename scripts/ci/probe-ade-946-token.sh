#!/usr/bin/env bash
# Probe for the question of who pays in every kind of project (ADE-946), on its own branch only.
set -uo pipefail
failed=0
broken=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -120; failed=1; fi
}
# change <file> <text that stands there once> <what stands there instead>
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
told() { grep -aE "^(test |a reading |unknown|none, |Antigravity first|the plan|named, |first, |second, |a consent |no chosen |the person|after the restart|generation )" run.log | cut -c1-900; }
l=crates/ade-core/src/pty/lifecycle
# half <what> <the cases that have to fall, and no other>
half() {
  echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"; shift
  run --no-fail-fast --lib -- unseen_payer:: --nocapture; told
  local fell; fell=$(grep -aoE "unseen_payer::[a-z_]+" <(sed -n "/^failures:$/,\$p" run.log | grep -aE "^    [a-z_:]+$") | sed "s/.*:://" | sort -u)
  local due; due=$(printf "%s\n" "$@" | sort -u)
  if [ -n "$fell" ] && [ "$fell" = "$due" ]; then echo "HALF RED: exactly the named cases fell"; failed=0
  else echo "HALF PROVES NOTHING, fell:"; echo "$fell"; echo "due:"; echo "$due"; failed=1; fi
  git checkout -q HEAD -- crates
}
CONSENT=a_consent_ends_no_question_in_a_project_that_never_chose_its_accounts
NONE=no_extra_charges_end_no_question_in_a_project_that_never_chose_its_accounts
CHOSE=an_account_the_person_chose_for_the_role_is_not_asked_about
GOES=an_agent_goes_on_with_a_session_unasked_and_asks_for_a_new_one
SILENT=an_agent_that_has_said_nothing_since_its_return_goes_on_unasked
OPENS=a_new_session_that_adehq_opens_after_a_restart_asks_nobody
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
cases)
  run --no-fail-fast --lib -- unseen_payer:: --nocapture; told ;;
older)
  run --no-fail-fast --lib -- account_plan:: antigravity approval role_choice
  run --no-fail-fast --tests -- antigravity agy ;;
half-rule)
  change $l/roles.rs "unchecked.is_some() || (account_id.is_none() && past.is_none());" "unchecked.is_some();"
  half "a start in a project without a plan is not marked" $CONSENT $NONE ;;
half-person)
  change $l/roles_approval.rs ".is_none_or(|(client, chosen)| client != role.client || chosen != id);" ".is_none_or(|_| true);"
  half "the person's choice for the role is not looked at" $CHOSE ;;
half-resume)
  change $l/roles.rs "launch.unnamed = relaunch_account.is_none() && resume.is_none();" "launch.unnamed = relaunch_account.is_none();"
  half "a session that goes on is marked too" $GOES $SILENT ;;
half-lying)
  change $l/roles/window_close.rs "can_resume: !binding.notes.contains(&AdapterNote::UnsupportedVersion)," "can_resume: true,"
  half "a session that cannot go on is looked for all the same" $OPENS ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
