import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

async function firstPlacement(page: Page) {
  await page.addInitScript(() => {
    const sample = () => {
      const grid = document.querySelector(".ov-grid");
      const deploy = grid?.querySelector('[data-block="deploy"]');
      const models = grid?.querySelector('[data-block="models"]');
      const limits = grid?.querySelector('[data-block="limits"]');
      if (
        models?.querySelector(".ov-models") &&
        models.getBoundingClientRect().width > 0 &&
        getComputedStyle(models).visibility === "visible"
      ) {
        const here = document.documentElement.dataset;
        const beside =
          deploy &&
          models.getBoundingClientRect().width ===
            deploy.getBoundingClientRect().width;
        here.adeModelsFrames =
          (here.adeModelsFrames ?? "") + (beside ? "S" : "B");
        if (limits?.querySelector(".ov-limit-windows")) {
          here.adeFirstQuotaPlacement ??= beside ? "beside" : "below";
        } else {
          here.adeBeforeQuota = beside ? "beside" : "below";
        }
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
}

async function checkUnanswered(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await firstPlacement(page);
  await page.goto("/?project=demo-lotos&probe_hold_limits");
  const grid = page.locator(".ov-grid");
  const limits = grid.locator('[data-block="limits"]');
  const models = grid.locator('[data-block="models"]');
  const expense = grid.locator('[data-block="spend"]');
  await expect(models.getByRole("link", { name: "Все модели" })).toBeVisible();
  await expect(limits.locator("[data-account]")).toHaveCount(0);
  const before = (await models.boundingBox())!;
  const limitsBefore = (await limits.boundingBox())!;
  expect(before.y).toBeGreaterThanOrEqual(limitsBefore.y + limitsBefore.height);
  expect(before.width).toBe((await expense.boundingBox())?.width);
  const root = page.locator("html");
  await expect(root).toHaveAttribute("data-ade-before-quota", "below");
  await page.evaluate(() =>
    window.dispatchEvent(new Event("probe-release-limits")),
  );
  await expect(root).toHaveAttribute(
    "data-ade-first-quota-placement",
    "beside",
  );
  const placements = await page.evaluate(async () => {
    for (let frame = 0; frame < 3; frame++) {
      await new Promise((done) => requestAnimationFrame(done));
    }
    return document.documentElement.dataset.adeModelsFrames;
  });
  expect(
    placements,
    "all visible Models frames (B = below, S = beside)",
  ).toMatch(/^B+S+$/);
  console.log(
    `ADE-938 Lotos held limits: ${placements} (B = below, S = beside)`,
  );
}

async function frame(
  page: Page,
  info: TestInfo,
  width: number,
  state: "folded" | "unfolded" | "two-accounts",
) {
  await page.setViewportSize({ width, height: 900 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  await page.goto("/?project=demo-lotos");
  const limits = page.getByRole("region", { name: "Лимиты проекта" });
  const models = page.getByRole("region", { name: "Модели" });
  const link = models.getByRole("link", { name: "Все модели" });
  const rows = limits.locator(".ov-limit:not([hidden])");
  const grid = page.locator(".ov-grid");
  await expect(link).toBeVisible();
  if (state === "unfolded") {
    await limits.getByRole("button", { name: "Показать все (4)" }).click();
    await expect(
      limits.getByRole("button", { name: "Свернуть" }),
    ).toBeVisible();
  }
  await expect(rows).toHaveCount(
    state === "two-accounts" ? 2 : state === "folded" ? 3 : 4,
  );
  if (width === 1440 && state === "folded") {
    const root = page.locator("html");
    await expect(root).toHaveAttribute(
      "data-ade-first-quota-placement",
      "beside",
    );
    console.log(
      `ADE-938 Lotos synchronous limits: ${await root.getAttribute("data-ade-models-frames")} (B = below, S = beside)`,
    );
  }
  await page.evaluate(() => document.fonts.ready);
  const layout = await grid.evaluate((element) => {
    const rect = (key: string) => {
      const box = element
        .querySelector(`[data-block="${key}"]`)!
        .getBoundingClientRect();
      return {
        left: box.left,
        width: box.width,
        top: box.top,
        height: box.height,
        bottom: box.bottom,
      };
    };
    const gap = Number.parseFloat(getComputedStyle(element).rowGap) || 0;
    const deploy = rect("deploy");
    const models = rect("models");
    const limits = rect("limits");
    const spend = rect("spend");
    const head = element.querySelector(".ov-models .ov-row-head")!;
    const link = head.querySelector(".ov-link")!;
    const summary = head.querySelector(".ov-models-summary")!;
    return {
      gap,
      deploy,
      models,
      limits,
      spend,
      bandAfterDeploy: models.top - deploy.bottom,
      bandAfterModels: spend.top - models.bottom,
      linkInsideModels:
        link.getBoundingClientRect().right <= models.left + models.width,
      linkOverflows: link.scrollWidth > link.clientWidth + 1,
      nameOverflows: summary.scrollWidth > summary.clientWidth + 1,
    };
  });
  console.log(
    `ADE-938 Lotos candidate ${width} ${state} ${JSON.stringify(layout)}`,
  );
  expect(layout.linkInsideModels).toBe(true);
  expect(layout.linkOverflows).toBe(false);
  if (state === "two-accounts") {
    expect(layout.models.width).toBeGreaterThan(layout.deploy.width);
    expect(layout.models.top).toBeGreaterThanOrEqual(layout.limits.bottom);
    expect(layout.deploy.bottom - layout.limits.bottom).toBeLessThanOrEqual(1);
  }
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

for (const width of [1200, 1440]) {
  for (const state of ["folded", "unfolded"] as const) {
    test(`Lotos full preview ${width} ${state}`, async ({ page }, info) => {
      if (width === 1440 && state === "folded") await checkUnanswered(page);
      await frame(page, info, width, state);
    });
  }
}

test("Lotos two-account preview at 1440", async ({ page }, info) => {
  await frame(page, info, 1440, "two-accounts");
});
