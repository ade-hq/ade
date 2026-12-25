#!/usr/bin/env bash
set -euo pipefail

# ADE-86: refuses on the owner's workstation; see scripts/local-test-guard.sh.
bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh" --script "${BASH_SOURCE[0]}" || exit $?
export ADE_LOCAL_TEST_GUARD_PASSED=${ADE_ALLOW_LOCAL_MEASURE:-}

export TMPDIR="$PWD/.tmp"
mkdir -p "$TMPDIR"

if [[ ! -f ui/dist/index.html ]]; then
  bun run build
fi

# ADE-747, a probe, never merged: the new cases of the core alone.
code=0
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-fail-fast -- \
  a_connection_takes_the_terminal_size a_phones_new_connection_ends \
  a_replaced_connection_ends_while --nocapture || code=1
cargo clippy --locked -p ade-core --all-targets --features test-loopback,sandbox -- -D warnings || code=1
exit $code
