#!/usr/bin/env bash
# Probe for ADE-969, on its own branch only. Every half here has to fail; one that stays green makes the job red.
set -uo pipefail
bad=0
M=crates/ade-core/src/accounts/moves.rs
MOVE=an_automatic_move_takes_nobody_to_an_account_with_a_token
half() {
  local title=$1 name; shift
  echo "=== $title"
  git --no-pager diff HEAD --stat -- crates | tail -8
  cargo test --locked -p ade-core --features sandbox --lib --no-fail-fast -- "$@" > run.log 2>&1
  echo "exit $?"
  if grep -q '^error' run.log; then grep -aA14 '^error' run.log | head -80; echo "BUILD FAILED"; bad=1; return; fi
  grep -aE "^test .*\.\.\.|^test result" run.log
  grep -aA9 "panicked at" run.log | cut -c1-900
  for name in "$@"; do
    if grep -aqE "^test .*::$name \.\.\. FAILED" run.log; then echo "HALF red   $title: $name"
    else echo "HALF GREEN $title: $name"; bad=1; fi
  done
}
opened() { python3 - "$@" <<'P'
import sys
p = "crates/ade-core/src/accounts/moves.rs"
s = open(p).read()
def once(a, b):
    global s
    assert s.count(a) == 1, (s.count(a), a)
    s = s.replace(a, b)
for part in sys.argv[1:]:
    if part == "arm":
        once('''                // A plan pays, and adehq cannot tell whose.
                Live::SignIn(live) if live.method.as_deref() == Some("oauth_token") => {
                    return Err(skipped(id, MoveSkipReason::BillingRouteUnknown));
                }
''', "")
    if part == "move":
        once('''                        && live.method.as_deref() == Some("claude.ai") => {}''',
             '''                        && matches!(live.method.as_deref(), Some("claude.ai" | "oauth_token")) => {}''')
    if part == "route":
        once("SignInState::SignedIn if live.method.as_deref() == Some(method) => {}",
             'SignInState::SignedIn if [Some(method), Some("oauth_token")].contains(&live.method.as_deref()) => {}')
open(p, "w").write(s)
P
}
echo "=== the head by itself"
cargo test --locked -p ade-core --features sandbox --lib -- "$MOVE" > run.log 2>&1 || bad=1
grep -aE "^test .*\.\.\.|^test result" run.log
opened arm;        half "341 to 342 taken out" "$MOVE"; git checkout -q HEAD -- crates
opened arm route;  half "341 to 342 taken out and 593 opened" "$MOVE"; git checkout -q HEAD -- crates
opened move;       half "a token taken by check_move_target alone" "$MOVE"; git checkout -q HEAD -- crates
opened move route; half "a token taken by check_move_target and by route" "$MOVE"; git checkout -q HEAD -- crates
MAIN=7d3466f6343ac44b7504b7973346231c6ac5bb36
for file in $(git diff --name-only $MAIN HEAD -- crates/ade-core/src | grep -vE '/tests/|/tests\.rs'); do
  if git cat-file -e "$MAIN:$file" 2>/dev/null; then git checkout -q $MAIN -- "$file" || exit 1; fi
done
half "the key cases of the head on the product 7d3466f6" \
  a_reset_sends_no_agent_on_where_a_key_pays \
  a_reset_writes_no_line_to_a_dialogue_where_a_key_pays \
  a_reset_sends_no_codex_agent_on_where_a_key_pays \
  a_restart_of_the_computer_starts_nobody_where_a_key_pays
exit "$bad"
