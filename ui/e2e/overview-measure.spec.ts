import { expect, test } from "@playwright/test";
import { recordOverview } from "./support/overview-measurement";

const scenes = [
  { name: "demo", search: "project=demo-lotos" },
  { name: "worst", search: "data=worst&project=worst-payments-gateway" },
  {
    name: "worst-long-name",
    search:
      "data=worst&project=worst-integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv",
  },
] as const;

for (const viewport of [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
  { width: 768, height: 1024 },
  { width: 1440, height: 900 },
]) {
  for (const { name, search } of scenes) {
    if (name === "worst-long-name" && viewport.width !== 1440) continue;

    test(`ADE-1149 settled ${name} overview at ${viewport.width}px`, async ({
      page,
    }) => {
      await page.setViewportSize(viewport);
      await page.goto("/?" + search);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const grid = page.locator(".ov-grid");
      await expect(
        grid.getByRole("heading", { name: "Ждёт вас" }),
      ).toBeVisible();
      const spend = grid.locator(".ov-spend");
      await expect(spend.locator(".ov-spend-summary")).toContainText(/токен/);
      await page.evaluate(async () => {
        await document.fonts.ready;
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        );
      });
      await recordOverview(page, "settled " + name);
    });
  }
}
