#!/usr/bin/env bash
set -euo pipefail

node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build
node .github/probes/ade-996-r11/print-room-decision.mjs
args=(--locked -p ade-core --features sandbox)
if [[ $1 == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

out=artifacts/ade-996-room
mkdir -p "$out"
failed=0
for name in \
  a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop \
  room_read_after_a_dated_reset_does_not_need_another_limits_answer
do
  log="$out/$name.log"
  cargo test "${args[@]}" --lib "$name" -- --nocapture >"$log" 2>&1 || failed=1
  cat "$log"
  if ! grep -Eq 'test result: (ok|FAILED)\. (1 passed; 0 failed|0 passed; 1 failed)' "$log" ||
     ! grep -Fq 'ROOM DECISION question' "$log"; then
    printf 'Missing named case or recovery decision for %s\n' "$name" >&2
    failed=1
  fi
done
exit "$failed"
