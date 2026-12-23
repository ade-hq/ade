import { expect, test } from "@playwright/test";

test("a case that fails on purpose", async ({ page }) => {
  await page.goto("/");
  await expect(page).toHaveTitle("not the title", { timeout: 1000 });
});
