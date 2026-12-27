import { expect, test } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";
import { shot } from "./core-build";

export function antigravityFrames(
  scene: string,
  show: (
    page: Page,
    language: "ru" | "en",
    size: { width: number; height: number },
  ) => Promise<Locator>,
) {
  for (const language of ["ru", "en"] as const) {
    for (const width of [390, 800, 1200] as const) {
      const name = scene + "-" + language + "-" + width;
      test("ADE-1023 frame " + name, async ({ page }) => {
        const size = { width, height: width === 390 ? 844 : 900 };
        await page.setViewportSize(size);
        const line = await show(page, language, size);
        await expect(line, "the frame shows " + scene).toBeVisible();
        await line.scrollIntoViewIfNeeded();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: "artifacts/ade-1023-frames/" + name + ".png",
          animations: "disabled",
        });
      });
    }
  }
}

export function frameLanguage(page: Page, language: "ru" | "en") {
  return page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
}
