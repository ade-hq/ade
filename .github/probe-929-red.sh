#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=3b4dd11384773a7be5a9e1aa9b66b04bdc6dc69d
base=da6df61f6d8591cc6db7afcbded3d71a13398a94
case_file=ui/e2e/launch-notice.spec.ts
limit_file=ui/e2e/limit-reset.spec.ts
mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e crates docs/contracts
printf '%s\n' "$candidate" > "$report/candidate.txt"

core() {
  local filter=$1 log=$2
  cargo test --locked -p ade-core --features sandbox --lib "$filter" -- --nocapture 2>&1 |
    tee "$report/$log.log"
}

browser_cases() {
  local engine=$1 log=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list "$@" 2>&1 | tee "$report/$log.log"
}

checks=0
if [[ $1 == core ]]; then
  changed_core=(
    crates/ade-core/src/agents/codex_binding.rs
    crates/ade-core/src/pty/launch_state.rs
    crates/ade-core/src/pty/lifecycle.rs
    crates/ade-core/src/store/usage.rs
  )
  trap 'git restore --source=HEAD -- "${changed_core[@]}"' EXIT
  core codex_launch_confirms_on core-after || checks=1
  grep -Fq '2 passed; 0 failed' "$report/core-after.log" || checks=1
  if (( checks == 0 )); then
    # Deliberately let an earlier generation's tokens leak into the launch.
    python3 - <<'PY'
from pathlib import Path
p = Path("crates/ade-core/src/store/usage.rs")
s = p.read_text()
before = "AND generation = coalesce(?2, (SELECT generation FROM terminals WHERE id = ?1))"
assert s.count(before) == 1
p.write_text(s.replace(before, before.replace(" = ", " <= ", 1)))
PY
    if core codex_launch_confirms_on_counted_usage core-stale-usage; then
      checks=1
    fi
    grep -Fq '1 failed' "$report/core-stale-usage.log" || checks=1
    grep -Fq 'right: Array []' "$report/core-stale-usage.log" || checks=1

    git restore --source="$base" -- "${changed_core[@]}"
    if core codex_launch_confirms_on core-before; then
      checks=1
    fi
    grep -Fq '2 failed' "$report/core-before.log" || checks=1
    grep -Fq 'right: "brief_running"' "$report/core-before.log" || checks=1
  fi
else
  fixture=ui/e2e/support/control-core.ts
  trap 'git restore --source=HEAD -- ui/src "$case_file" "$fixture"' EXIT
  bun run build
  browser_cases chromium chromium "$case_file" || checks=1
  grep -Eq '^[[:space:]]+3 passed' "$report/chromium.log" || checks=1
  browser_cases chromium limit-rechecks "$limit_file" --grep 'an agent at its limit has started|the restart is a button without the pointer on it' || checks=1
  grep -Eq '^[[:space:]]+9 passed' "$report/limit-rechecks.log" || checks=1

  python3 - <<'PY'
from pathlib import Path

path = Path("ui/e2e/support/control-core.ts")
code = path.read_text()
before = '      case "terminal.list":\n'
assert code.count(before) == 1
stand = r'''
      case "terminal.attach": {
        const terminal = setup.terminals.find((tab) => tab.id === args.terminal_id);
        if (!terminal) break;
        const stream = 11;
        const codex = terminal.agent?.client === "codex";
        const bytes = encoder.encode(codex ? "$ codex\r\n\r\nРаботаю над задачей.\r\n" : "$ claude\r\n");
        reply(id, {
          stream,
          mode: args.mode ?? "control",
          mode_used: "snapshot",
          generation: terminal.generation,
          state: terminal.state,
          size: terminal.size,
          output_epoch: setup.epoch,
          seq_head: bytes.length,
        });
        send({
          t: "evt",
          stream,
          name: "stream.snapshot",
          data: {
            snap: 1,
            seq: bytes.length,
            generation: terminal.generation,
            ...terminal.size,
            encoding: "vt-replay-1",
            bytes: bytes.length,
          },
        });
        const message = new Uint8Array(17 + bytes.length);
        message[0] = 1;
        const header = new DataView(message.buffer, 1);
        header.setUint8(0, 2);
        header.setUint8(1, 1);
        header.setUint32(4, stream);
        header.setBigUint64(8, BigInt(bytes.length));
        message.set(bytes, 17);
        channel?.({ index: index++, message });
        return;
      }
      case "terminal.detach":
      case "terminal.resize":
      case "stream.ack":
        return reply(id, {});
'''
path.write_text(code.replace(before, stand + before))
PY
  cat .github/probe-929-frames.ts >> "$case_file"
  browser_cases webkit webkit "$case_file" --grep 'ADE-929 Russian frames' || checks=1
  find artifacts/browser -name 'ade-929-ru-*.png' -exec cp {} "$report/frames/" \;
  for width in 390 800 1200; do
    for state in codex-first-turn no-report confirmed; do
      test -s "$report/frames/ade-929-ru-$width-$state.png" || checks=1
    done
  done
  git restore --source=HEAD -- "$case_file" "$fixture"

  git restore --source="$base" -- ui/src
  bun run build
  if browser_cases chromium chromium-before "$case_file"; then
    checks=1
  fi
  grep -Eq '^[[:space:]]+3 failed' "$report/chromium-before.log" || checks=1
  find artifacts/browser -name error-context.md -exec cp --parents {} "$report/" \;
fi
exit "$checks"
