#!/usr/bin/env bash
set -euo pipefail

step=$1
arm=$2
out=artifacts/ade-1088-dated-gate
mkdir -p "$out"
node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build

if [[ $arm == without-dated-filter ]]; then
  node --input-type=module <<'JS'
import fs from 'node:fs';
const path = 'crates/ade-core/src/agents/claude/limit_stop.rs';
const source = fs.readFileSync(path, 'utf8');
const dated = '\n                        .filter(|limit| limit.resets_at.is_none())';
if (source.split(dated).length !== 2) throw new Error('Cannot locate the dated stop filter');
fs.writeFileSync(path, source.replace(dated, ''));
JS
fi

common=(--locked -p ade-core --features test-loopback,sandbox)
if [[ $step == compile ]]; then
  cargo clippy "${common[@]}" --tests -- -D warnings
  exit
fi

[[ $step == rounds ]]
cargo test "${common[@]}" --lib --no-run > "$out/build.log" 2>&1 || {
  tail -n 100 "$out/build.log"
  exit 1
}

prefix=ipc::control::tests::account_plan::standing::goes_on::lost_prompt
dated=a_dated_limit_with_a_missing_stop_id_keeps_its_known_reset
assertion='a Stop without an ID must not mark a dated limit as undated'
failures=0
run_case() {
  local name=$1 label=$2 expected_failure=${3:-} code=0
  local log="$out/$label.log"
  cargo test "${common[@]}" --lib "$prefix::$name" -- --exact --nocapture > "$log" 2>&1 || code=$?
  printf '\n%s %s\n' "$arm" "$label"
  cat "$log"
  if [[ -n $expected_failure ]]; then
    if ((code != 101)) || ! grep -q '^test result: FAILED\. 0 passed; 1 failed;' "$log" ||
        ! grep -qF "$expected_failure" "$log"; then
      failures=$((failures + 1))
    fi
  elif ((code != 0)) || ! grep -q '^test result: ok\. 1 passed; 0 failed;' "$log"; then
    failures=$((failures + 1))
  fi
}

case "$arm" in
  linux-dated|windows-dated)
    for n in {1..10}; do run_case "$dated" "dated-$n"; done
    if [[ $arm == linux-dated ]]; then
      run_case matching_stop_ids_clear_the_limit_without_an_undated_wait matched
      run_case a_key_account_with_a_missing_stop_id_keeps_its_existing_resume_path key
    fi
    ;;
  without-dated-filter)
    run_case "$dated" dated-control "$assertion"
    ;;
  *) exit 2 ;;
esac
printf '\n%s: %d unexpected results\n' "$arm" "$failures"
((failures == 0))
