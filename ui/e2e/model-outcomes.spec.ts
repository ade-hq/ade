import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const dataset of ["demo", "worst"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1440, height: 900 },
  ]) {
    test(`model ratings with ${dataset} data at ${String(viewport.width)}`, async ({
      page,
    }, info) => {
      await page.setViewportSize(viewport);
      await page.goto(
        `/?data=${dataset}&section=resources&view=models&model_outcomes=1`,
      );
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const rating = page.getByRole("region", {
        name: "Рейтинг по первому ревью",
      });
      await expect(rating).toBeVisible();
      const rows = rating.locator("[data-rating]");
      await expect(rows.first()).toHaveAttribute("data-rating", "shown");
      await expect(
        rows.filter({ hasText: "Мало задач с ревью" }).first(),
      ).toBeVisible();
      await expect(
        rows.locator("dt").filter({ hasText: "Токенов на задачу" }).first(),
      ).toBeVisible();
      const clipped = await rating.evaluate((section) => {
        const viewportWidth = document.documentElement.clientWidth;
        return Array.from(
          section.querySelectorAll(
            ".model-outcome-model, .model-outcome-counts",
          ),
        ).some((element) => {
          const box = element.getBoundingClientRect();
          return (
            box.right > viewportWidth ||
            element.scrollWidth > element.clientWidth
          );
        });
      });
      expect(clipped).toBe(false);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(
          `${info.project.name}-${String(viewport.width)}-model-outcomes-${dataset}.png`,
        ),
        fullPage: true,
        animations: "disabled",
      });
    });
  }
}
