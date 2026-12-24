import { expect, test, type Page } from "@playwright/test";

const open = async (page: Page, width: number) => {
  await page.setViewportSize({ width, height: 900 });
  await page.goto("/");
  await expect(page.locator("body")).toBeAttached();
};

test("one engine: WebKit", { tag: "@webkit" }, ({ page }) => open(page, 390));

test("one engine: Chromium", { tag: "@chromium" }, ({ page }) =>
  open(page, 390),
);

test("both engines without a reason", ({ page }) => open(page, 390));

for (const width of [390, 1440]) {
  test(
    `a reason and a measure at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: { type: "why-widths", description: "the page may scroll" },
    },
    async ({ page }) => {
      await open(page, width);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    },
  );

  test(
    `a reason and nothing measured at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: { type: "why-widths", description: "it looks different" },
    },
    ({ page }) => open(page, width),
  );
}
