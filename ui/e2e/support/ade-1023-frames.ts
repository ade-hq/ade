import { expect, type Locator, type Page } from "@playwright/test";
import { shot } from "./core-build";

export async function antigravityFrame(
  page: Page,
  target: Locator,
  scene: string,
  language: "ru" | "en",
) {
  await expect(target).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await target.scrollIntoViewIfNeeded();
  await shot(page, {
    path: "artifacts/ade-1023-frames/" + scene + "-" + language + "-390.png",
    animations: "disabled",
  });
}
