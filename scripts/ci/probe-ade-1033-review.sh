#!/bin/bash
set -euo pipefail
prefix=ipc::control::tests::account_plan::unknown_limit
gate=crates/ade-core/src/accounts/gate.rs
scope=crates/ade-core/src/accounts/unknown_limit.rs
cargo_args=(--locked -p ade-core --features test-loopback,sandbox --lib)
log=$(mktemp)
trap 'rm -f "$log"' EXIT

if [[ "$1" == cases ]]; then
  cargo test "${cargo_args[@]}" "$prefix::" -- --nocapture | tee "$log"
  grep -Fx 'running 10 tests' "$log"
  grep -F 'test result: ok. 10 passed; 0 failed;' "$log"
  exit
fi

# Restore the old, account-only verification precisely. Keep the new scenes.
git show 0dbf07bd1298cbeaaf6a51d6d0820119e8f38cfe:"$scope" > "$scope"
python3 - "$gate" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
old = '    if !press.agrees(row)\n'
assert text.count(old) == 1
path.write_text(text.replace(old, '    if press.invalid(row)\n', 1), encoding="utf-8", newline="\n")
PY

for name in \
  changed_charge_terms_invalidate_the_unknown_offer_when_room_is_known \
  changed_charge_terms_invalidate_the_unknown_offer_on_all_accounts; do
  status=0
  cargo test "${cargo_args[@]}" "$prefix::$name" -- --exact --nocapture >"$log" 2>&1 || status=$?
  cat "$log"
  test "$status" = 101
  grep -Fx 'running 1 test' "$log"
  grep -F 'changed charge terms must refuse the old unknown-limit yes:' "$log" | grep -F '"ok":true'
  grep -F 'left: Null' "$log"
  grep -F "test $prefix::$name ... FAILED" "$log"
done

cargo test "${cargo_args[@]}" "$prefix::unchanged_charge_terms_keep_the_unknown_offer_when_room_is_known" \
  -- --exact --nocapture | tee "$log"
grep -Fx 'running 1 test' "$log"
grep -F 'test result: ok. 1 passed; 0 failed;' "$log"
