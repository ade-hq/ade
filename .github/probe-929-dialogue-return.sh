#!/usr/bin/env bash
set -euo pipefail

report=artifacts/review
candidate=f4a8d0deeb789300612332e733a07f283d599bfa
dialogue=ui/e2e/dialogue.spec.ts
title='ADE-800 closes agent details before focusing the terminal from Dialogue at 800×600'
config=ui/playwright.config.ts
terminals=ui/src/core/ProjectTerminals.tsx
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e "$config" .github/workflows/quick.yml
git rev-parse "$candidate" > "$report/candidate.txt"
trap 'git restore --source=HEAD -- "$config" "$terminals"' EXIT

# Keep the case's tag and include it in both engines for this probe.
sed -i '/grepInvert:/d' "$config"

node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
import assert from "node:assert/strict";

const file = "ui/src/core/ProjectTerminals.tsx";
const code = readFileSync(file, "utf8");
const before = `    const current = terminal();
    // Switching from Dialogue mounts a fresh terminal after its fonts load.
    // Let the emulator take the request when its input is ready.
    const returning = !terminalShown() && current && !stoppedRole() && client();
    if (returning) setTerminalToFocus({ id: current.id, from: startPlace() });
    setView("terminal");
    onSettled(() => {
      revealQuietly(screenRegion, { block: "nearest" });
      if (!returning)
        focusQuietly(screenRegion?.querySelector<HTMLElement>("textarea"));
    });`;
const after = `    setView("terminal");
    onSettled(() => revealQuietly(screenRegion, { block: "nearest" }));`;
assert.equal(code.split(before).length, 2, file);
writeFileSync(file, code.replace(before, after));
JS

bun run build

result=0
for engine in chromium webkit; do
  log="$report/$engine-without-focus.log"
  if bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --trace=retain-on-failure --reporter=list --output="$report/traces-$engine" \
    "$dialogue" --grep "$title" 2>&1 | tee "$log"; then
    result=2
  fi
  grep -Eq '^[[:space:]]+1 failed' "$log" || result=2
  grep -Fq 'toBeFocused() failed' "$log" || result=2
  grep -Fq 'at /work/ui/e2e/dialogue.spec.ts:3181:' "$log" || result=2
done

if [[ "$result" == 0 ]]; then
  echo "Both browsers passed the Details closure assertions and failed at terminal focus."
  exit 1
fi
exit "$result"
