import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

const scenes = [
  "one",
  "two-of-eight",
  "three-with-idle",
  "three-alone",
  "four-alone",
];

async function frame(page: Page, info: TestInfo, name: string) {
  const result = await page.locator(".ov-grid").evaluate((grid) => {
    const cards = Array.from(
      grid.querySelectorAll<HTMLElement>(":scope > .ov-cell"),
      (cell) => {
        const box = cell.querySelector(".ov-card")?.getBoundingClientRect();
        return { block: cell.dataset.block, box };
      },
    );
    const entry = (block: string) =>
      cards.find((row) => row.block === block)?.box;
    const ci = entry("ci")!;
    const limits = entry("limits")!;
    const expense = entry("spend")!;
    const beside = (box: DOMRect) =>
      box.y >= ci.y && Math.abs(box.x - ci.x) < 1 && box.right < limits.x;
    const left = cards.filter(({ box }) => box && beside(box));
    const last = left.at(-1)!;
    const beforeExpense = left.filter(({ block }) => block !== "spend").at(-1)!;
    const strip = limits.bottom - last.box!.bottom;
    return {
      rows: grid.querySelectorAll(
        '[data-block="limits"] .ov-limit:not([hidden])',
      ).length,
      quotaRows: Array.from(
        grid.querySelectorAll('[data-block="limits"] .ov-limit-windows'),
      ).filter((windows) => windows.getClientRects().length).length,
      leftBlocks: left.map(({ block }) => block),
      lastBlock: last.block,
      lastBottom: last.box!.bottom,
      limitsBottom: limits.bottom,
      strip,
      beforeExpenseBottom: beforeExpense.box!.bottom,
      expenseHeight: expense.height,
      expenseWidth: expense.width,
      expensePacked: beside(expense),
      rowGap: Number.parseFloat(getComputedStyle(grid).rowGap),
    };
  });
  console.log("ADE973_NO_DEPLOY " + JSON.stringify({ name, ...result }));
  await shot(page, {
    path: info.outputPath(`${name}.png`),
    animations: "disabled",
  });
}

for (const revision of ["candidate", "main"]) {
  for (const scene of scenes) {
    const label = `${revision}-ru-1200-${scene}`;
    test(`ADE-973 no-Deploy ${revision} ${scene} @chromium`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width: 1200, height: 1800 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await page.goto(`/?project=demo-lotos&ade973_no_deploy=${scene}`);
      const limits = page.locator('.ov-grid > [data-block="limits"]');
      const expense = page.locator('.ov-grid > [data-block="spend"]');
      await expect(expense.locator("a")).toBeVisible();
      await expect(limits.locator(".ov-limit:visible").first()).toBeVisible();
      await expect(
        page.locator('.ov-grid > [data-block="deploy"]'),
      ).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready);
      await frame(page, info, `${label}-folded`);
      const toggle = limits.locator(".ov-limit-actions button");
      if (await toggle.isVisible()) {
        await toggle.click();
        await expect(toggle).toHaveText("Свернуть");
        await frame(page, info, `${label}-opened`);
      }
    });
  }
}
