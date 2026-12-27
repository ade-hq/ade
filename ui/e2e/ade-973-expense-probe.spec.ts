import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

type Locale = "ru" | "en";
const show = {
  ru: { all: "Показать все (8)", less: "Свернуть", spend: "Расход" },
  en: { all: "Show all (8)", less: "Show less", spend: "Usage" },
};
const cell = (page: Page, block: string) =>
  page.locator(`.ov-grid > .ov-cell[data-block="${block}"]`);
const rows = (page: Page) => cell(page, "limits").locator(".ov-limit:visible");
const rings = (page: Page) =>
  cell(page, "limits").locator(".ov-limit-windows:visible");

async function open(page: Page, locale: Locale, width: number, fixture = "") {
  await page.setViewportSize({ width, height: 1100 });
  await page.addInitScript(
    (lang) => localStorage.setItem("ade.ui.language.v1", lang),
    locale,
  );
  await page.goto(`/?project=demo-lotos${fixture}`);
  await expect(cell(page, "spend").locator("a")).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

async function closePaint(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
}

async function layout(page: Page) {
  return page.locator(".ov-grid").evaluate((grid) => {
    const box = (id: string) => {
      const node = grid.querySelector(`[data-block="${id}"] > .ov-card`)!;
      const { x, y, width, height, bottom } = node.getBoundingClientRect();
      return { x, y, width, height, bottom };
    };
    const limits = box("limits");
    const deploy = box("deploy");
    const models = box("models");
    const spend = box("spend");
    const spendBeside =
      spend.x === models.x &&
      Math.abs(spend.width - models.width) < 1 &&
      Math.abs(spend.width - deploy.width) < 1;
    const pane = grid.closest(".pane");
    const gap = Number.parseFloat(getComputedStyle(grid).rowGap);
    const blank = spendBeside
      ? Math.abs(limits.bottom - spend.bottom)
      : models.width > deploy.width
        ? limits.bottom - deploy.bottom
        : limits.bottom - models.bottom;
    return {
      limits,
      deploy,
      models,
      spend,
      spendBeside,
      gap,
      emptyBand: Math.max(0, blank),
      modelsToSpend: spend.y - models.bottom,
      paneScroll: pane?.scrollTop ?? 0,
    };
  });
}

async function frame(
  page: Page,
  info: TestInfo,
  name: string,
  baseline: boolean,
) {
  const boxes = await layout(page);
  console.log("ADE973_FRAME " + JSON.stringify({ name, baseline, ...boxes }));
  if (!baseline)
    await shot(page, {
      path: info.outputPath(`${info.project.name}-${name}.png`),
      animations: "disabled",
    });
  return boxes;
}

async function pressList(page: Page, before: string, after: string) {
  const button = cell(page, "limits").getByRole("button", {
    name: before,
    exact: true,
  });
  await button.scrollIntoViewIfNeeded();
  const from = (await button.boundingBox())!;
  const x = from.x + from.width / 2;
  const y = from.y + from.height / 2;
  const scrollBefore = (await layout(page)).paneScroll;
  await page.mouse.click(x, y);
  const next = cell(page, "limits").getByRole("button", {
    name: after,
    exact: true,
  });
  await expect(next).toBeVisible();
  await closePaint(page);
  const to = (await next.boundingBox())!;
  const outcome = await next.evaluate(
    (element, point) => ({
      focused: element === document.activeElement,
      focus: document.activeElement?.getAttribute("class") ?? null,
      underPointer: element.contains(
        document.elementFromPoint(point.x, point.y),
      ),
    }),
    { x, y },
  );
  return {
    ...outcome,
    buttonDelta: to.y - from.y,
    scrollBefore,
    scrollAfter: (await layout(page)).paneScroll,
  };
}

for (const baseline of [false, true]) {
  for (const locale of ["ru", "en"] as const) {
    for (const width of [1200, 1440]) {
      test(`ADE-973 ${baseline ? "main" : "candidate"} frames ${locale} ${width}`, async ({
        browser,
      }, info) => {
        test.setTimeout(120_000);
        for (const count of [1, 2, 3, 8, 0]) {
          const page = await browser.newPage();
          try {
            await open(
              page,
              locale,
              width,
              count ? `&probe_ade973_count=${count}` : "",
            );
            const label = `${locale}-${width}-${count || "lotos"}`;
            await expect(rows(page)).toHaveCount(count === 8 ? 2 : count || 3);
            const folded = await frame(page, info, `${label}-folded`, baseline);
            if (count === 8) {
              const opened = await pressList(
                page,
                show[locale].all,
                show[locale].less,
              );
              await expect(rows(page)).toHaveCount(8);
              const unfolded = await frame(
                page,
                info,
                `${label}-unfolded`,
                baseline,
              );
              const closed = await pressList(
                page,
                show[locale].less,
                show[locale].all,
              );
              await expect(rows(page)).toHaveCount(2);
              const refolded = await frame(
                page,
                info,
                `${label}-refolded`,
                baseline,
              );
              console.log(
                "ADE973_PRESS " +
                  JSON.stringify({ label, baseline, opened, closed }),
              );
              if (!baseline) {
                expect.soft(folded.spendBeside, `${label} folded`).toBe(false);
                expect
                  .soft(unfolded.spendBeside, `${label} unfolded`)
                  .toBe(true);
                expect
                  .soft(refolded.spendBeside, `${label} refolded`)
                  .toBe(false);
                expect
                  .soft(opened.underPointer, `${label} pointer after Show all`)
                  .toBe(true);
                expect
                  .soft(closed.underPointer, `${label} pointer after Show less`)
                  .toBe(true);
              }
            }
            if (!count && width === 1200) {
              const spend = cell(page, "spend");
              await spend
                .getByRole("button", { name: show[locale].spend, exact: true })
                .click();
              await expect(spend.locator(".ov-row-panel")).toBeVisible();
              await frame(page, info, `${label}-expense-open`, baseline);
              const content = await spend
                .locator(".ov-row-panel")
                .evaluate((panel) => ({
                  width: panel.clientWidth,
                  scrollWidth: panel.scrollWidth,
                  text: panel.textContent,
                }));
              console.log(
                "ADE973_EXPENSE " +
                  JSON.stringify({ label, baseline, ...content }),
              );
            }
          } finally {
            await page.close();
          }
        }
      });
    }
  }
}

test("ADE-973 candidate Models and Expense move together when limits arrive and stay through a note", async ({
  page,
}, info) => {
  await page.addInitScript(() => {
    const history: string[] = [];
    const sample = () => {
      const grid = document.querySelector(".ov-grid");
      const rect = (id: string) =>
        grid
          ?.querySelector(`[data-block="${id}"] > .ov-card`)
          ?.getBoundingClientRect();
      const deploy = rect("deploy");
      const models = rect("models");
      const spend = rect("spend");
      if (deploy && models && spend && deploy.width > 0) {
        const place = (width: number) =>
          Math.abs(width - deploy.width) < 1 ? "S" : "B";
        const state = place(models.width) + place(spend.width);
        if (history.at(-1) !== state) history.push(state);
        document.documentElement.dataset.ade973Placement = history.join(" ");
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });

  await open(page, "ru", 1200, "&probe_ade973_sequence");
  await expect(rows(page)).toHaveCount(3);
  await expect(rings(page)).toHaveCount(0);
  const root = page.locator("html");
  await expect(root).toHaveAttribute("data-ade973-placement", "BB");
  await frame(page, info, "ru-1200-sequence-statuses", false);
  const send = (detail: string) =>
    page.evaluate((value) => {
      window.dispatchEvent(
        new CustomEvent("probe-ade973-reading", { detail: value }),
      );
    }, detail);
  await send("numbers");
  await expect(rings(page)).toHaveCount(3);
  await closePaint(page);
  const numbers = await frame(page, info, "ru-1200-sequence-numbers", false);
  await send("note");
  await expect(
    cell(page, "limits").getByText(/новых данных нет/),
  ).toBeVisible();
  await closePaint(page);
  const note = await frame(page, info, "ru-1200-sequence-note", false);
  console.log(
    "ADE973_SEQUENCE " + (await root.getAttribute("data-ade973-placement")),
  );
  await expect(root).toHaveAttribute("data-ade973-placement", "BB SS");
  expect(note.models.y).toBe(numbers.models.y);
  expect(note.spend.y).toBe(numbers.spend.y);
});
