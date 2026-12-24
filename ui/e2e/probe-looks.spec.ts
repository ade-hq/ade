import { expect, test } from "@playwright/test";

test("the page has a body", { tag: "@webkit" }, async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("body")).toBeAttached();
});
