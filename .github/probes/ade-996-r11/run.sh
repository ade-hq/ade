#!/usr/bin/env bash
set -euo pipefail

step=$1
arm=$2
case "$arm" in
  *-native) features=sandbox ;;
  *-loopback) features=test-loopback,sandbox ;;
  *) exit 2 ;;
esac

node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build

args=(--locked -p ade-core --features "$features")
if [[ $step == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

out=artifacts/ade-996-r11
mkdir -p "$out"
if [[ $step == focused ]]; then
  pre=a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop
  post=room_read_after_a_dated_reset_does_not_need_another_limits_answer
  done=qwen_and_opencode_only_count_a_proved_completion
  early=stop_before_the_first_undated_handoff_clears_its_wait
  late=stop_after_an_undated_handoff_removes_the_wait_immediately
  pair=stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff
  resume=resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff
  recovery=crates/ade-core/src/pty/lifecycle/roles/recovery.rs
  state=crates/ade-core/src/agents/claude.rs
  waits=crates/ade-core/src/store/undated_limits.rs
  stored=crates/ade-core/src/store/claude.rs
  base=f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59
  git fetch --depth=1 origin "$base"

  case_log() {
    cargo test "${args[@]}" --lib "$1" -- --nocapture 2>&1 | tee "$out/$2.log"
  }
  green() {
    case_log "$1" "$1"
    grep -F 'test result: ok. 1 passed; 0 failed' "$out/$1.log"
  }
  red() {
    local name=$1 control=$2 expected=$3
    cargo clippy "${args[@]}" --tests -- -D warnings
    if case_log "$name" "$control"; then
      printf '%s\n' "Unexpected pass: $control" >&2
      exit 1
    fi
    grep -F 'test result: FAILED. 0 passed; 1 failed' "$out/$control.log"
    grep -F "$expected" "$out/$control.log"
  }

  green "$pre"
  green "$post"
  green "$done"
  green "$early"
  green "$late"
  green "$pair"
  green "$resume"

  # Control for the wall clock passing the reset while the reading still predates the stop.
  git restore --source="$base" -- "$recovery"
  red "$pre" pre-stop-room 'room asked before the stop must not start an agent at its limit'
  git restore -- "$recovery"

  # Control for omitting the dated reset exception entirely.
  node --input-type=module - "$recovery" <<'JS'
import fs from 'node:fs';
const file = process.argv[2];
const original = fs.readFileSync(file, 'utf8');
const removed = original.replace(
  '&& (mark.resets_at.is_some_and(|reset| reset <= evidence)\n            || since.is_some_and(|since| {\n                crate::agents::standing::claude_read_reset(reading, since).is_some()\n            }))',
  '&& since.is_some_and(|since| {\n            crate::agents::standing::claude_read_reset(reading, since).is_some()\n        })',
);
if (original === removed) throw new Error('Dated reset exception not found');
fs.writeFileSync(file, removed);
JS
  red "$post" after-reset-room 'one new limits question for pre-stop room, none for room read after reset'
  git restore -- "$recovery"

  git restore --source="$base" -- "$state"
  red "$done" unproved-completion 'assertion `left == right` failed: QwenCode'
  git restore -- "$state"

  node --input-type=module - "$waits" <<'JS'
import fs from 'node:fs';
const file = process.argv[2];
const original = fs.readFileSync(file, 'utf8');
const removed = original.replace(
  '        if self.recovery_mark(terminal, generation)?.stop.as_deref() == Some("stopped") {\n            return Ok(None);\n        }\n',
  '',
);
if (original === removed) throw new Error('Explicit stop guard not found');
fs.writeFileSync(file, removed);
JS
  red "$early" early-stop 'Stop must remove the undated wait before its first quota question and notice'
  red "$late" late-stop 'Stop must take away an already visible undated wait'
  red "$pair" paired-stop 'the stopped worker must not be counted alongside the waiting worker'
  git restore -- "$waits"

  node --input-type=module - "$stored" <<'JS'
import fs from 'node:fs';
const file = process.argv[2];
const original = fs.readFileSync(file, 'utf8');
const from = original.indexOf('        if let Some(limit) = state\n            .carried_limit\n            .as_mut()');
const until = original.indexOf('        if state.unfinished_undated_carry()', from);
if (from < 0 || until < from) throw new Error('Restarted undated carry not found');
fs.writeFileSync(file, original.slice(0, from) + original.slice(until));
JS
  red "$resume" original-wait 'resuming at the same undated limit starts a fresh wait'
  git restore -- "$stored"
  git diff --exit-code
  exit
fi

[[ $step == cases ]]
log="$out/core.log"
set +e
cargo test "${args[@]}" --no-fail-fast 2>&1 | tee -i "$log"
code=${PIPESTATUS[0]}
set -e

if [[ $arm == windows-* ]]; then
  node --input-type=module - "$log" "$code" <<'JS'
import fs from 'node:fs';
import { LIST, parts, readList } from './scripts/ci/windows-tests.mjs';
const [log, code] = process.argv.slice(2);
const result = parts[1].read({ log: fs.readFileSync(log, 'utf8'), exit: Number(code) });
const { known, flaky } = readList(fs.readFileSync(LIST, 'utf8'));
const unexpected = result.failures.filter((name) => !known.has(name) && !flaky.has(name));
console.log(`${result.passed} passed; ${result.failures.length} failed; ${unexpected.length} new`);
for (const problem of result.problems) console.log(problem);
for (const name of unexpected) console.log(`New failure: ${name}`);
if (result.problems.length || unexpected.length) process.exitCode = 1;
JS
else
  exit "$code"
fi
