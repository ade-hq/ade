import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const locale of ["ru-RU", "en-US"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1024, height: 768 },
    { width: 1200, height: 800 },
    { width: 1440, height: 900 },
  ]) {
    test.describe(`Shipped project controls at ${viewport.width}px in ${locale}`, () => {
      test.use({ viewport, locale });

      test("project Settings, header and top bar omit unfinished controls", async ({
        page,
      }, info) => {
        await page.goto("/?project=demo-lotos&tab=settings");
        await expect(page.locator(".project-settings")).toBeVisible();
        await expect(page.locator("#project-title")).toBeVisible();
        await expect(page.locator(".topbar")).toBeVisible();
        if (viewport.width >= 1024)
          await expect(page.locator("#projects")).toBeVisible();
        if (viewport.width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();
        await expect(
          page.locator(
            ".project-head-run, .project-head-actions, .topbar-bell, .user-row, .project-settings-remove",
          ),
        ).toHaveCount(0);
        await expect(
          page.getByRole("button", {
            name: /^(Voice input|Голосовой ввод)$/,
            includeHidden: true,
          }),
        ).toHaveCount(0);

        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        await shot(page, {
          path: info.outputPath(
            `ade-267-${locale}-${viewport.width}-settings.png`,
          ),
          animations: "disabled",
          fullPage: true,
        });

        if (viewport.width < 1200) {
          await page.locator(".topbar-menu").click();
          const drawer = page.locator(".drawer[open]");
          await expect(drawer).toBeVisible();
          await expect(drawer.locator(".user-row")).toHaveCount(0);
          if (viewport.width === 1024)
            await shot(page, {
              path: info.outputPath(`ade-267-${locale}-1024-drawer.png`),
              animations: "disabled",
            });
        }

        await page.goto("/?project=demo-lotos&tab=code");
        const code = page.getByRole("tabpanel", { name: /^(Code|Код)$/ });
        await expect(code).toBeVisible();
        await expect(
          code.getByRole("button", {
            name: /^(Open in IDE|Открыть в IDE)$/,
            includeHidden: true,
          }),
        ).toHaveCount(0);
      });
    });
  }
}
