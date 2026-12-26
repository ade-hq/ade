import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const width of [1200, 1440]) {
  test(`Lotos Overview bands at ${width}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
    });
    await page.goto("/?project=demo-lotos");
    const limits = page.getByRole("region", { name: "Лимиты проекта" });
    const showAll = limits.getByRole("button", { name: /^Показать все/ });
    const grid = page.locator(".ov-grid");
    await expect(limits).toBeVisible();
    await expect(grid.locator('[data-block="spend"]')).toBeVisible();
    await page.evaluate(() => document.fonts.ready);

    for (const state of ["folded", "unfolded"] as const) {
      let opened = false;
      if (state === "unfolded" && (await showAll.isVisible())) {
        await showAll.click();
        await expect(
          limits.getByRole("button", { name: "Свернуть", exact: true }),
        ).toBeVisible();
        opened = true;
      }
      const layout = await grid.evaluate((element) => {
        const gap = Number.parseFloat(getComputedStyle(element).rowGap) || 0;
        const boxes = Array.from(
          element.querySelectorAll<HTMLElement>(":scope > .ov-cell"),
          (cell) => {
            const box = cell.getBoundingClientRect();
            const card = cell.firstElementChild?.getBoundingClientRect();
            return {
              id: cell.dataset.block,
              title: cell.querySelector("h3")?.textContent,
              top: Math.round(box.top),
              bottom: box.bottom,
              left: box.left,
              width: box.width,
              height: box.height,
              cardHeight: card?.height,
            };
          },
        );
        const tops = [...new Set(boxes.map((box) => box.top))].sort(
          (a, b) => a - b,
        );
        return {
          gap,
          boxes,
          bands: tops.flatMap((top, index) => {
            const next = tops[index + 1];
            if (next === undefined) return [];
            const row = boxes.filter((box) => box.top === top);
            const bottom = Math.max(...row.map((box) => box.bottom));
            return next - bottom - gap > 1
              ? [
                  {
                    px: next - bottom,
                    after: row.map((box) => box.id),
                    before: boxes
                      .filter((box) => box.top === next)
                      .map((box) => box.id),
                  },
                ]
              : [];
          }),
          rows: Array.from(
            element.querySelectorAll<HTMLElement>(
              '[data-block="limits"] .ov-limit:not([hidden])',
            ),
            (row) => ({
              label: row.querySelector(".ov-limit-name")?.textContent,
              windows: row.querySelectorAll(".ov-limit-fill").length,
            }),
          ).filter((row) => row.label),
        };
      });
      console.log(
        `ADE-938 Lotos ${width} ${state} ${JSON.stringify({ opened, ...layout })}`,
      );
      await grid
        .locator('[data-block="spend"]')
        .evaluate((cell) =>
          cell.scrollIntoView({ block: "nearest", behavior: "instant" }),
        );
      await shot(page, {
        path: info.outputPath(`ade-938-lotos-${width}-${state}.png`),
        animations: "disabled",
      });
    }
  });
}
