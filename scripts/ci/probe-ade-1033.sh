#!/bin/bash
set -euo pipefail

group=$1
prefix=ipc::control::tests::account_plan::unknown_limit
source=crates/ade-core/src/accounts/unknown_limit.rs
cargo_args=(--locked -p ade-core --features test-loopback,sandbox --lib)
log=$(mktemp)
trap 'rm -f "$log"' EXIT

if [[ "$group" == cases ]]; then
  cargo test "${cargo_args[@]}" "$prefix::" -- --nocapture | tee "$log"
  grep -Fx 'running 7 tests' "$log"
  grep -F 'test result: ok. 7 passed; 0 failed;' "$log"
  exit
fi

case "$group" in
  changed-terms)
    name=an_unknown_limit_offer_is_replaced_after_a_term_change_and_cannot_be_replayed
    assertion='changed account terms must get a new question'
    old='&& self.terms.is_some_and(|shown| terms(row) == Some(shown))'
    new='&& self.terms.is_some()'
    ;;
  foreign-operation)
    name=a_named_unknown_limit_asks_once_and_binds_the_consent_to_one_start
    assertion='a foreign operation must get its own question'
    old='&& offer.scope == scope'
    new='&& offer.scope.account == scope.account && offer.scope.principal == scope.principal && offer.scope.op == scope.op'
    ;;
  extra-charge)
    name=an_unknown_limit_yes_alone_does_not_allow_possible_extra_charges
    assertion='a limit-only yes cannot authorize possible extra charges'
    old='&& offer.may_charge == confirmation.confirm_extra_charge'
    new='&& (offer.may_charge || !confirmation.confirm_extra_charge)'
    ;;
  *)
    echo "Unknown probe lane: $group" >&2
    exit 2
    ;;
esac

python3 - "$source" "$old" "$new" <<'PY'
from pathlib import Path
import sys

path, old, new = sys.argv[1:]
source = Path(path)
text = source.read_text(encoding="utf-8")
assert text.count(old) == 1, old
source.write_text(text.replace(old, new, 1), encoding="utf-8", newline="\n")
PY

status=0
cargo test "${cargo_args[@]}" "$prefix::$name" -- --exact --nocapture >"$log" 2>&1 || status=$?
cat "$log"
test "$status" = 101
grep -Fx 'running 1 test' "$log"
grep -F "$assertion:" "$log"
grep -F 'left: Bool(true)' "$log"
grep -F 'right: false' "$log"
grep -F "test $prefix::$name ... FAILED" "$log"
