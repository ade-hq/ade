// Probe only, never merged: the two sentences with «Открыть терминал».
import { expect, test } from "@playwright/test";
import {
  addControlCore,
  eachReason,
  teamId,
  workerRole,
} from "./support/control-core";

for (const [width, height] of [
  [390, 844],
  [1440, 900],
] as const) {
  for (const [name, url] of [
    ["project", `/?project=${teamId}`],
    ["overview", "/?section=overview"],
  ] as const) {
    test(`probe-862 ${name} ${width}`, async ({ page }) => {
      const reasons = eachReason();
      const asks = {
        kind: "role",
        role_id: workerRole,
        key: "dev-2",
        title: "Разработчик 2",
      } as const;
      const answers = [
        [reasons.overage_account, "woken"],
        [{ ...reasons.api_account, requester: asks }, "stopped"],
        [{ ...reasons.external_worktree, requester: asks }, "unwoken"],
        [reasons.ignored_files, "later"],
      ] as const;
      await page.setViewportSize({ width, height });
      await addControlCore(page, {
        available: true,
        approvals: answers.map(([approval]) => approval),
        sessions: [],
        consents: [],
        letters: Object.fromEntries(
          answers.map(([approval, letter]) => [approval.id, letter]),
        ),
      });
      await page.goto(url);
      for (const [approval] of answers) {
        const item = page.locator(`[data-approval="${approval.id}"]`);
        await item.locator(".approval-row").click();
        await item
          .getByRole("button", { name: "Разрешить", exact: true })
          .click();
        await expect(item).toHaveCount(0);
      }
      await expect(page.locator(".approval-kept")).toHaveCount(4);
      await page.waitForTimeout(500);
      await page.screenshot({
        path: `artifacts/probe-862/tab-${name}-${width}.png`,
        fullPage: width === 390,
      });
    });
  }
}
