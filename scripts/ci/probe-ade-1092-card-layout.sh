#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == setup ]]; then
  if [[ $TREE == main ]]; then git restore --source=179fe9c91948140eb70fbabd2bd6403017bae0f7 --worktree -- ui; fi
  node --input-type=module <<'NODE'
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const audit = `
    await page.evaluate(() => document.fonts.ready);
    const boxes = await page.evaluate(() =>
      Array.from(document.querySelectorAll(
        "main, header, footer, nav, .project-head, .project-body, .project-terminals > *, .terminal-tabs, .terminal-tab.is-active, .project-terminals, .terminal-head, .role-tab-header, .role-tab-row, .terminal-tabs-row, .terminal-panel, .role-views, .role-view-terminal, .terminal-display, .terminal-screen, .transcript-drawer, .stopped-role, .stopped-role button, .stopped-role time, .stopped-role p, .stopped-role-notes, .previous-messages",
      )).map((element) => {
        const b = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        return {
          tag: element.tagName, class: element.className, x: b.x, y: b.y, w: b.width, h: b.height,
          padding: style.paddingBlock, gap: style.rowGap, scroll: element.scrollTop,
          display: style.display, overflow: style.overflowY,
        };
      }),
    );
    console.info("ADE-1092 stopped geometry", JSON.stringify({
      viewport: page.viewportSize(), scroll: await page.evaluate(() => window.scrollY), boxes,
    }));
    await page.screenshot({ path: info.outputPath("stopped-layout.png"), animations: "disabled" });
`;
for (const [path, title, point] of [
  ["ui/e2e/role-tab.spec.ts", "a stopped agent's start is whole in sight", "    await expect(start).toBeInViewport({ ratio: 1 });"],
  ["ui/e2e/roster-start.spec.ts", "the paid Start hint fits a long account name", "        await expect(cost).toBeInViewport({ ratio: 1 });"],
]) {
  const source = readFileSync(path, "utf8");
  const at = source.indexOf(point, source.indexOf(title));
  assert.ok(at > 0);
  writeFileSync(path, source.slice(0, at) + audit + source.slice(at));
}
NODE
  exit
fi

case "$ARM" in
  short) file=role-tab; name="a stopped agent's start is whole in sight at 390x740" ;;
  long) file=roster-start; name="the paid Start hint fits a long account name at 390px" ;;
esac
bash scripts/browser-e2e.sh "ui/e2e/$file.spec.ts" --project="$ENGINE" \
  --grep "$name" --workers=1 --retries=0 --reporter=list
