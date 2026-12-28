#!/usr/bin/env bash
set -euo pipefail

step=$1
arm=$2
base=f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59
probe=.github/probes/ade-996-r11
args=(--locked -p ade-core --features sandbox)
pre=a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop
post=room_read_after_a_dated_reset_does_not_need_another_limits_answer
done_case=qwen_and_opencode_only_count_a_proved_completion
early=stop_before_the_first_undated_handoff_clears_its_wait
late=stop_after_an_undated_handoff_removes_the_wait_immediately
pair=stopping_one_of_two_undated_workers_leaves_the_other_in_the_handoff
resume=resuming_a_stopped_worker_at_an_undated_limit_starts_a_new_handoff

node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build

case "$arm" in
  room-head|room-base-full|room-base-room)
    if [[ $arm != room-head ]]; then
      git fetch --depth=1 origin "$base"
      git restore --source="$base" -- crates/ade-core/src/pty/lifecycle/roles/recovery.rs
      scene=crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs
      value=100
      if [[ $arm == room-base-room ]]; then value=30; fi
      node --input-type=module - "$scene" "$value" <<'JS'
import fs from "node:fs";
const [file, value] = process.argv.slice(2);
const source = fs.readFileSync(file, "utf8");
const loop = "    for used in [100, 30] {\n        dated_recovery_after_reset(false, used).await;\n    }";
if (source.split(loop).length !== 2) throw new Error("Missing pre-stop room fixture");
fs.writeFileSync(file, source.replace(loop, `    dated_recovery_after_reset(false, ${value}).await;`));
JS
    fi
    node "$probe/print-room-decision.mjs"
    ;;
  old-completion)
    git fetch --depth=1 origin "$base"
    git restore --source="$base" -- crates/ade-core/src/agents/claude.rs
    ;;
  old-stop)
    node --input-type=module - crates/ade-core/src/store/undated_limits.rs <<'JS'
import fs from "node:fs";
const file = process.argv[2];
const source = fs.readFileSync(file, "utf8");
const guard = '        if self.recovery_mark(terminal, generation)?.stop.as_deref() == Some("stopped") {\n            return Ok(None);\n        }\n';
if (source.split(guard).length !== 2) throw new Error("Missing explicit Stop guard");
fs.writeFileSync(file, source.replace(guard, ""));
JS
    ;;
  old-carry)
    node --input-type=module - crates/ade-core/src/store/claude.rs <<'JS'
import fs from "node:fs";
const file = process.argv[2];
const source = fs.readFileSync(file, "utf8");
const from = source.indexOf("        if let Some(limit) = state\n            .carried_limit\n            .as_mut()");
const until = source.indexOf("        if state.unfinished_undated_carry()", from);
if (from < 0 || until < from) throw new Error("Missing fresh start of the carried wait");
fs.writeFileSync(file, source.slice(0, from) + source.slice(until));
JS
    ;;
  head) ;;
  *) exit 2 ;;
esac

if [[ $step == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi

[[ $step == cases ]]
out="artifacts/ade-996-r11/$arm"
mkdir -p "$out"
failed=0
case_log() {
  cargo test "${args[@]}" --lib "$1" -- --nocapture 2>&1 | tee "$out/$1.log"
}
green() {
  case_log "$1" || return 1
  grep -F 'test result: ok. 1 passed; 0 failed' "$out/$1.log"
}
red() {
  if case_log "$1"; then
    printf 'Unexpected pass of %s (%s)\n' "$1" "$arm" >&2
    return 1
  fi
  grep -F 'test result: FAILED. 0 passed; 1 failed' "$out/$1.log" || return 1
  grep -F "$2" "$out/$1.log"
}

case "$arm" in
  room-head)
    green "$pre" || failed=1
    green "$post" || failed=1
    pattern='ROOM DECISION question.*verdict=Room unknown=false older=true unknown_gate=false'
    [[ $(grep -Ec "$pattern" "$out/$pre.log") == 2 ]] || failed=1
    if grep -Eq "$pattern" "$out/$post.log"; then failed=1; fi
    ;;
  room-base-full)
    red "$pre" 'room asked before the stop must not start an agent at its limit' || failed=1
    ;;
  room-base-room)
    red "$pre" 'one new limits question for pre-stop room, none for room read after reset' || failed=1
    ;;
  head)
    for name in "$done_case" "$early" "$late" "$pair" "$resume"; do
      green "$name" || failed=1
    done
    ;;
  old-completion)
    red "$done_case" 'assertion `left == right` failed: QwenCode' || failed=1
    ;;
  old-stop)
    red "$early" 'Stop must remove the undated wait before its first quota question and notice' || failed=1
    red "$late" 'Stop must take away an already visible undated wait' || failed=1
    red "$pair" 'the stopped worker must not be counted alongside the waiting worker' || failed=1
    ;;
  old-carry)
    red "$resume" 'resuming at the same undated limit starts a fresh wait' || failed=1
    ;;
esac
exit "$failed"
