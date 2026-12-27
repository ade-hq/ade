import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

test("status-only idle row opens beside Expense at 1200px @chromium", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1200, height: 1100 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await page.goto("/?project=demo-lotos&ade973_status_only_idle");
  const card = (block: string) =>
    page.locator(`.ov-grid > [data-block="${block}"] > .ov-card`);
  const limits = card("limits");
  const rows = limits.locator(".ov-limit:visible");
  await expect(rows).toHaveCount(3);
  await limits
    .getByRole("button", { name: "Показать все (4)", exact: true })
    .click();
  await expect(rows).toHaveCount(4);
  await expect(limits.locator(".ov-limit-windows:visible")).toHaveCount(3);
  await expect(limits).toHaveAttribute("data-spend-room", "narrow");
  await page.evaluate(() => document.fonts.ready);

  const models = (await card("models").boundingBox())!;
  const expense = (await card("spend").boundingBox())!;
  const limitsBox = (await limits.boundingBox())!;
  expect(Math.abs(expense.width - models.width)).toBeLessThan(1);
  expect(Math.abs(expense.x - models.x)).toBeLessThan(1);
  expect(expense.y).toBeGreaterThan(models.y);
  console.log(
    "ADE973_R3_FRAME " + JSON.stringify({ models, expense, limits: limitsBox }),
  );
  await shot(page, {
    path: info.outputPath("ru-1200-three-working-status-only-idle-open.png"),
    animations: "disabled",
  });
});
