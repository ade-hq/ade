#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=96c8b05ff06571f94d027861d8a4623644a98c3c
before=48e7f75d0f106d4871f504bf29780d5a8e9dab31
cases=ui/e2e/unread-audience.spec.ts
fixture=ui/e2e/support/control-core.ts
mkdir -p "$report/frames"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e ui/e2e-phone crates docs/contracts
git rev-parse "$candidate" > "$report/candidate.txt"
trap 'git restore --source=HEAD -- ui/src "$cases" "$fixture"' EXIT

browser_cases() {
  local engine=$1 log=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --reporter=list "$cases" "$@" 2>&1 | tee "$report/$log.log"
}

checks=0
bun run build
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
        const bytes = encoder.encode(codex ? "$ codex\r\n" : "$ claude\r\n");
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

cat .github/probe-930-frames.ts >> "$cases"
browser_cases webkit webkit --grep "ADE-930 (the whole idle state|stopped PM roster frame|compact both marks frame)" || checks=1
grep -Eq '^[[:space:]]+3 passed' "$report/webkit.log" || checks=1
find artifacts/browser -name 'ade-930-*.png' -exec cp {} "$report/frames/" \;
find artifacts/browser -name error-context.md -exec cp --parents {} "$report/" \;
test -s "$report/frames/ade-930-ru-800-stopped-pm-roster.png" || checks=1
test -s "$report/frames/ade-930-ru-800-compact-both-marks.png" || checks=1

git restore --source=HEAD -- "$cases" "$fixture"
git restore --source="$before" -- ui/src/core/core.css
bun run build
if browser_cases webkit webkit-before --grep "ADE-930 the whole idle state"; then
  checks=1
fi
grep -Eq '^[[:space:]]+1 failed' "$report/webkit-before.log" || checks=1
grep -Fq 'element.scrollWidth <= element.clientWidth' "$report/webkit-before.log" || checks=1
find artifacts/browser -name error-context.md -exec cp --parents {} "$report/" \;
exit "$checks"
