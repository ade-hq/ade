// Probe, never to be merged: the settings of ADE-463 on a phone, for the PM.
import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

test.skip(({ browserName }) => browserName !== "chromium", "pictures");
test.use({
  viewport: { width: 390, height: 1000 },
  hasTouch: true,
  isMobile: true,
});

test("the settings on a phone", async ({ page }, info) => {
  const save = (name: string) =>
    shot(page, {
      path: info.outputPath(`phone-${name}-390.png`),
      animations: "disabled",
    });
  await page.goto("./?section=settings");
  await expect(page.locator(".settings-link-hint").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  await save("menu");

  await page.goto("./?section=settings&settings=general");
  const row = page.locator(".terminal-font-setting");
  const list = row.getByRole("combobox");
  await expect(list).toHaveText("JetBrains Mono (обычный)");
  await page.evaluate(() => document.fonts.ready);
  await list.scrollIntoViewIfNeeded();
  await save("closed");

  await list.click();
  await page.getByRole("option", { name: "Другой…" }).click();
  await row.getByRole("textbox").fill("Fira Kode");
  const apply = row.getByRole("button", { name: "Применить" });
  await apply.click();
  await expect(row.getByRole("alert")).not.toBeEmpty();
  await apply.scrollIntoViewIfNeeded();
  await save("refused");
});
