// Frames of ADE-692 on a probe branch; the case itself is on the task's branch.
import { expect, test } from "@playwright/test";
import { addControlCore } from "./support/control-core";
import { shot } from "./support/core-build";
import { mergedTask, partsLeftOut } from "./support/waiting-core";

for (const width of [390, 1440])
  test(`frames of what is not done, ru, ${String(width)}`, async ({
    page,
  }, info) => {
    const frame = (name: string) =>
      shot(page, {
        path: info.outputPath(`ade-692-ru-${String(width)}-${name}.png`),
        animations: "disabled",
      });
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...partsLeftOut(),
    });
    await page.goto("/?section=overview");
    const row = page.locator(`[data-waiting="${mergedTask}"]`);
    await expect(row).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await frame("1-closed-row");
    await row.getByRole("button").first().click();
    await expect(row.getByRole("button", { name: "Понятно" })).toBeVisible();
    await frame("2-opened-row");
    await row.getByRole("button", { name: "Открыть задачу PAY-12" }).click();
    await expect(page.locator(".task-left-out")).toBeVisible();
    await frame("3-task-page");
  });
