// Probe only, never merged: frames of the four sentences of ADE-862.
import { expect, test } from "@playwright/test";
import { addControlCore, eachReason, teamId } from "./support/control-core";

for (const language of ["ru", "en"] as const) {
  for (const [width, height] of [
    [390, 844],
    [1024, 768],
    [1200, 800],
    [1440, 900],
  ] as const) {
    for (const [name, url] of [
      ["project", `/?project=${teamId}`],
      ["overview", "/?section=overview"],
    ] as const) {
      if (language === "en" && (width === 1024 || width === 1200)) continue;
      test(`probe-862 ${name} ${language} ${width}`, async ({ page }) => {
        const reasons = eachReason();
        const answers = [
          [reasons.overage_account, "woken"],
          [reasons.api_account, "stopped"],
          [reasons.external_worktree, "unwoken"],
          [reasons.ignored_files, "later"],
        ] as const;
        await page.setViewportSize({ width, height });
        await page.addInitScript((locale) => {
          localStorage.setItem("ade.ui.language.v1", locale);
        }, language);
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
        const frame = async (step: string) => {
          await page.waitForTimeout(500);
          await page.screenshot({
            path: `artifacts/probe-862/${name}-${language}-${width}-${step}.png`,
            fullPage: true,
          });
        };
        const items = page.locator("[data-approval]");
        await expect(items.first()).toBeVisible();
        await frame("0-asked");
        for (const [approval] of answers) {
          const item = page.locator(`[data-approval="${approval.id}"]`);
          await item.locator(".approval-row").click();
          await item
            .getByRole("button", {
              name: language === "ru" ? "Разрешить" : "Approve",
              exact: true,
            })
            .click();
          await expect(item).toHaveCount(0);
          if (approval === answers[0][0]) await frame("1-after-first");
        }
        await expect(page.locator(".approval-kept")).toHaveCount(4);
        await frame("2-after-all");
        await page.locator(".approval-kept").first().scrollIntoViewIfNeeded();
        await page.screenshot({
          path: `artifacts/probe-862/${name}-${language}-${width}-3-view.png`,
        });
      });
    }
  }
}

// A press that both consents and approves: the toast and the note together.
for (const [width, height] of [
  [390, 844],
  [1440, 900],
] as const) {
  test(`probe-862 consent ru ${width}`, async ({ page }) => {
    const approval = eachReason().overage_account;
    await page.setViewportSize({ width, height });
    await addControlCore(page, {
      available: true,
      approvals: [approval],
      sessions: [],
      consents: [],
      letters: { [approval.id]: "woken" },
    });
    await page.goto(`/?project=${teamId}`);
    const item = page.locator(`[data-approval="${approval.id}"]`);
    await item.locator(".approval-row").click();
    await item
      .getByRole("button", { name: "Разрешать в этом проекте" })
      .click();
    await expect(page.locator(".approval-kept")).toHaveCount(1);
    await page.locator(".approval-kept").scrollIntoViewIfNeeded();
    await page.screenshot({
      path: `artifacts/probe-862/consent-ru-${width}.png`,
    });
  });
}
