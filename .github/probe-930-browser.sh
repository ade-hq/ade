#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=$1
mode=${2:-all}
base=122686ba393a1627118be4020a0fc9e2aef71d93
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
if [[ $mode == all ]]; then
  browser_cases chromium chromium || checks=1
  grep -Eq '^[[:space:]]+4 passed' "$report/chromium.log" || checks=1
fi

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
browser_cases webkit webkit --grep "ADE-930 Russian unread frames" || checks=1
find artifacts/browser -name 'ade-930-ru-*.png' -exec cp {} "$report/frames/" \;
for width in 390 800 1024 1200 1440; do
  for state in lead-working lead-unread worker-routed; do
    test -s "$report/frames/ade-930-ru-$width-$state.png" || checks=1
  done
done
if [[ $mode == frames ]]; then
  exit "$checks"
fi
git restore --source=HEAD -- "$cases" "$fixture"

git restore --source="$base" -- ui/src
bun run build
if browser_cases chromium chromium-before; then
  checks=1
fi
grep -Eq '^[[:space:]]+4 failed' "$report/chromium-before.log" || checks=1
find artifacts/browser -name error-context.md -exec cp --parents {} "$report/" \;
exit "$checks"
