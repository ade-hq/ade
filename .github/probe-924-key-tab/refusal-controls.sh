#!/usr/bin/env bash
set -euo pipefail

base=crates/ade-core/src/pty
cases="$base/account_key/tests.rs"
output=$(mktemp)
trap 'git restore -- "$base/account_key.rs" "$base/mod.rs"; rm -f "$output"' EXIT

expect_failure() {
  local name=$1
  local assertion=$2
  local line
  line=$(grep -nF "$assertion" "$cases" | cut -d: -f1)
  [[ "$line" =~ ^[0-9]+$ ]]
  if cargo test --locked -p ade-core --features test-loopback,sandbox --lib -- \
    "pty::account_key::tests::$name" --exact >"$output" 2>&1; then
    cat "$output"
    return 1
  fi
  cat "$output"
  grep -Fx 'running 1 test' "$output"
  grep -F "account_key/tests.rs:$line:" "$output"
  grep -F 'test result: FAILED. 0 passed; 1 failed' "$output"
}

python3 - "$base/account_key.rs" <<'PY'
from pathlib import Path
import sys

file = Path(sys.argv[1])
text = file.read_text()
marker = '        if self.shown == refusal {'
assert text.count(marker) == 1
file.write_text(text.replace(
    marker,
    '        if refusal.is_none() {\n'
    '            return (false, false);\n'
    '        }\n' + marker,
))
PY
expect_failure a_mended_settings_file_clears_the_same_generations_key_refusal \
  'assert!(cleared.key_route_refusal.is_none());'
git restore -- "$base/account_key.rs"

python3 - "$base/mod.rs" <<'PY'
from pathlib import Path
import sys

file = Path(sys.argv[1])
text = file.read_text()
marker = 'if matches!(terminal.state, State::Running | State::Exited) {'
assert text.count(marker) == 1
file.write_text(text.replace(marker, 'if terminal.state == State::Running {'))
PY
expect_failure an_ended_generation_keeps_its_key_route_refusal_until_replaced \
  'assert_eq!(ended.key_route_refusal, Some(reason));'
