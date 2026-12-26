#!/usr/bin/env bash
# Probe for the rule of ADE-946 for an account without a number, on its own branch only.
set -uo pipefail
failed=0
F="--features test-loopback,sandbox"
run() {
  echo "=== $*"
  cargo test --locked -p ade-core $F "$@" > run.log 2>&1; local status=$?
  echo "exit $status"
  grep -aA14 -E '^error(\[|: could not compile)' run.log | head -150
  grep -aE "^test result|^test .*FAILED|^     Running" run.log
  if ((status)); then echo "--- panics"; grep -aA8 "panicked at" run.log | cut -c1-900 | head -120; fi
  if ((status)); then sed -n '/^failures:/,$p' run.log | cut -c1-1500 | head -300; failed=1; fi
}
case $PART in
compile)
  cargo clippy --locked --workspace --all-targets -- -D warnings && cargo clippy --locked -p ade-core --all-targets $F -- -D warnings && echo "CLIPPY clean" || failed=1 ;;
border)
  C=an_automatic_move_goes_to_no_account_without_a_number
  run --no-fail-fast --lib -- never_numbered::
  ((failed)) && exit 1
  run --lib -- $C --nocapture
  grep -aoE "(notices [0-9]|the refused choice).*" run.log | cut -c1-900
  ((failed)) && exit 1
  p=crates/ade-core/src/pty/lifecycle/managed_plan.rs; m=crates/ade-core/src/accounts/moves.rs; h=crates/ade-core/src/pty/lifecycle/handovers.rs
  green=0
  g=crates/ade-core/src/pty/lifecycle/gates.rs; l=crates/ade-core/src/pty/lifecycle/moves.rs
  python3 - $g '                            none_free = cause.code == ErrorCode::NoAccount;
' '                            eprintln!("CAUSE {:?} {:?}", cause.code, cause.details);
' <<'PY' || exit 1
import sys
name, mark, line = sys.argv[1:]
text = open(name, encoding="utf8").read(); assert text.count(mark) == 1
open(name, "w", encoding="utf8").write(text.replace(mark, line + mark))
PY
  python3 - $l '                // One held since the choice stays in the plan, so the next choice names its hold.
' '                if let Err(cause) = &result { eprintln!("LEFT OUT {candidate} by the new session: {:?} {:?}", cause.code, cause.details); }
' '            if !admitted_ok {' <<'PY' || exit 1
import re, sys
name, mark, line, _ = sys.argv[1:]
text = open(name, encoding="utf8").read(); assert text.count(mark) == 1
text = text.replace(mark, line + mark)
at = text.index("let admitted = (binding.resumable && client == binding.client).then(||")
end = text.index("            });\n", at) + len("            });\n")
text = text[:end] + '            if let Some(Err(cause)) = &admitted { eprintln!("LEFT OUT {candidate} as the target: {:?} {:?}", cause.code, cause.details); }\n' + text[end:]
open(name, "w", encoding="utf8").write(text)
PY
  half() {
    failed=0; echo "=== HALF $1"; git diff -U0 -- crates | grep -a "^[-+@]"
    run --no-fail-fast --lib -- $C --nocapture
    grep -aoE "(notices [0-9]|the refused choice|LEFT OUT|CAUSE).*" run.log | cut -c1-900
    ((failed)) && echo "=== RED at half $1" || { echo "=== still green at half $1"; green=1; }
  }
  sed -i '/^pub(super) fn choose_after_reset/,/^}/s/asker: Asker::Core,/asker: Asker::Person,/' $p
  half "1: a move chooses as a person does"
  sed -i 's/^            LimitVerdict::Unknown => return Err(skipped(id, MoveSkipReason::ReadingUnknown)),$/            LimitVerdict::Unknown => {}/' $m
  half "2: and its target may have no number"
  sed -i 's/check_start_gates(id, request.project, Gates::Strict)/check_start_gates(id, request.project, Gates::Pressed)/' $m
  half "3: and its target passes the gates as for a person"
  sed -i 's/if asked { Gates::Pressed } else { Gates::Strict }/Gates::Pressed/' $h
  half "4: and a new session there too"
  failed=$green ;;
esac
exit "$failed"
