#!/usr/bin/env bash
set -euo pipefail
gate=crates/ade-core/src/accounts/gate.rs
roles=crates/ade-core/src/pty/lifecycle/roles.rs
store=crates/ade-core/src/store/accounts.rs
base=8b57ce8d009711c63f5166fd0ecc5ada753d030e
vendor_window=announced_reset::vendor_window::
cargo_case() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$1" -- --nocapture "${@:2}"
}
positive() {
  local filter=$1 total=$2 log result=0
  shift 2
  log=$(mktemp)
  cargo_case "$filter" "$@" > "$log" 2>&1 || result=$?
  cat "$log"
  test "$result" = 0
  grep -F "test result: ok. $total passed;" "$log"
  rm "$log"
}
red() {
  local filter=$1 expected=$2 summary=${3:-required} log result=0
  log=$(mktemp)
  cargo_case "$filter" > "$log" 2>&1 || result=$?
  cat "$log"
  test "$result" != 0 &&
    grep -F 'running 1 test' "$log" &&
    grep -E "thread '.*::${filter}'.*panicked at " "$log" &&
    grep -F "$expected" "$log" &&
    { [[ "$summary" == optional ]] || grep -F 'test result: FAILED. 0 passed; 1 failed;' "$log"; }
  local verdict=$?
  rm "$log"
  return "$verdict"
}

if [[ "$1" == positive ]]; then
  if [[ "$RUNNER_OS" == Windows ]]; then
    positive "$vendor_window" 17 \
      --skip a_question_started_before_a_vendor_stop_cannot_release_it \
      --skip a_neighbours_repeat_cannot_discard_a_question_asked_after_the_stop
  else
    positive "$vendor_window" 19
  fi
  positive a_claude_key_report_cannot_be_overridden_by_full_limit_consent 1
  positive a_full_limit_confirmation_cannot_move_a_past_session 1
  exit
fi

trap 'git restore -- "$gate" "$roles" "$store"' EXIT
failed=0
git restore --source="$base" -- "$gate"
red a_stale_full_reading_still_allows_a_confirmed_start_on_all_accounts 'the confirmed stale window can start:' || failed=1
red a_stale_full_reading_still_allows_a_confirmed_resume_on_all_accounts 'the confirmed stale window can start:' || failed=1
git restore -- "$gate"

python3 - "$gate" "$roles" "$store" <<'PY'
from pathlib import Path
from sys import argv

gate, roles, store = map(Path, argv[1:])
def change(path, before, after):
    source = path.read_text()
    assert source.count(before) == 1, before
    path.write_text(source.replace(before, after), newline="\n")

change(
    gate,
    "row.account.has_no_plan() || service.accounts.proofs.names_a_key(row)",
    "row.account.has_no_plan()",
)
change(
    roles,
    """        let gates = if past.as_ref().is_some_and(past::Selection::moving) {
            if args.confirm_full_limit.is_some() {
                return Err(invalid("/args/confirm_full_limit"));
            }
            gates.without_full_confirmation()
        } else {
            gates
        };
""",
    "",
)
change(
    store,
    """                let saved: Option<Millis> = row.get("gate_at")?;""",
    """                let saved: Option<Millis> = None;""",
)
PY
red a_claude_key_report_cannot_be_overridden_by_full_limit_consent 'a client-reported key cannot use full-limit consent:' || failed=1
red a_full_limit_confirmation_cannot_move_a_past_session 'full-limit consent cannot move a past session:' || failed=1
red a_native_vendor_stop_keeps_its_time_after_the_generation_ends "finishing the generation must keep the native vendor stop's cutoff" optional || failed=1
git restore -- "$gate" "$roles" "$store"

# Repeat the original negative against its original product revision. The
# corrected move assertion must pass; only the next assertion can prove it.
earlier=65b578f2ffdadd0600f4ba253375f2acae8829e3
mapfile -t product < <(git diff --name-only "$earlier" "$ADE_1000_HEAD" -- crates | grep -v '/tests/')
trap 'git restore -- "${product[@]}"' EXIT
git restore --source="$earlier" -- "${product[@]}"
red a_confirmation_cannot_move_a_session_or_pay_by_key 'confirmed full-limit consent cannot pay by key:' || failed=1
exit "$failed"
