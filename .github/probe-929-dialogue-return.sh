#!/usr/bin/env bash
set -euo pipefail

mode=$1
report=artifacts/review
candidate=f4a8d0deeb789300612332e733a07f283d599bfa
dialogue=ui/e2e/dialogue.spec.ts
launch=ui/e2e/launch-notice.spec.ts
title='ADE-800 closes agent details before focusing the terminal from Dialogue at 800×600'
config=ui/playwright.config.ts
menu=ui/src/shell/MoreMenu.tsx
terminals=ui/src/core/ProjectTerminals.tsx
mkdir -p "$report"
git diff --quiet "$candidate" HEAD -- ui/src ui/e2e "$config" .github/workflows/quick.yml
git rev-parse "$candidate" > "$report/candidate.txt"
trap 'git restore --source=HEAD -- "$config" "$menu" "$terminals"' EXIT

# Keep both suites' real tags and run them in both engines for this probe.
sed -i '/grepInvert:/d' "$config"

if [[ "$mode" == without-close-focus ]]; then
  node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
import assert from "node:assert/strict";

function change(file, before, after) {
  const code = readFileSync(file, "utf8");
  assert.equal(code.split(before).length, 2, file);
  writeFileSync(file, code.replace(before, after));
}

const menu = "ui/src/shell/MoreMenu.tsx";
change(menu,
  '      const element = root();\n      if (',
  `      const element = root();
      if (
        element?.classList.contains("role-details") &&
        event.target instanceof Element &&
        event.target.closest(".role-tab-dialog[data-dialogue]")
      ) return;
      if (`);
change(menu,
  `      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (open() && next instanceof Node && root && !root.contains(next))`,
  `      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (
          props.class === "role-details" &&
          next instanceof Element &&
          next.closest(".role-tab-dialog[data-dialogue]")
        ) return;
        if (open() && next instanceof Node && root && !root.contains(next))`);

change("ui/src/core/ProjectTerminals.tsx",
  `    const current = terminal();
    // Switching from Dialogue mounts a fresh terminal after its fonts load.
    // Let the emulator take the request when its input is ready.
    const returning = !terminalShown() && current && !stoppedRole() && client();
    if (returning) setTerminalToFocus({ id: current.id, from: startPlace() });
    setView("terminal");
    onSettled(() => {
      revealQuietly(screenRegion, { block: "nearest" });
      if (!returning)
        focusQuietly(screenRegion?.querySelector<HTMLElement>("textarea"));
    });`,
  `    setView("terminal");
    onSettled(() => revealQuietly(screenRegion, { block: "nearest" }));`);
JS
fi

bun run build

cases() {
  local engine=$1 name=$2
  shift 2
  bun run e2e:browser --project="$engine" --workers=1 --retries=0 \
    --repeat-each=3 --trace=retain-on-failure --reporter=list \
    --output="$report/traces-$name" "$@" 2>&1 | tee "$report/$name.log"
}

result=0
for engine in chromium webkit; do
  if [[ "$mode" == fixed ]]; then
    cases "$engine" "$engine-dialogue" "$dialogue" --grep "$title" || result=1
    grep -Eq '^[[:space:]]+3 passed' "$report/$engine-dialogue.log" || result=1
    cases "$engine" "$engine-launch" "$launch" || result=1
    grep -Eq '^[[:space:]]+9 passed' "$report/$engine-launch.log" || result=1
    continue
  fi

  if cases "$engine" "$engine-before" "$dialogue" --grep "$title"; then
    result=2
  fi
  log="$report/$engine-before.log"
  grep -Eq '^[[:space:]]+3 failed' "$log" || result=2
  test "$(grep -Fc 'toHaveAttribute(expected) failed' "$log")" -eq 3 || result=2
  test "$(grep -Ec 'at /work/ui/e2e/dialogue.spec.ts:3179:' "$log")" -eq 3 || result=2
done

if [[ "$mode" == without-close-focus && "$result" == 0 ]]; then
  echo "Both browsers failed at the unchanged Details closure assertion in all three rounds."
  exit 1
fi
exit "$result"
