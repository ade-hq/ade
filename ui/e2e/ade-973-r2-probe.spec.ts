import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

const locales = {
  ru: { all: "Показать все (8)", less: "Свернуть", spend: "Расход" },
  en: { all: "Show all (8)", less: "Show less", spend: "Usage" },
};
type Locale = keyof typeof locales;
const cell = (page: Page, block: string) =>
  page.locator(`.ov-grid > .ov-cell[data-block="${block}"]`);
const rows = (page: Page) => cell(page, "limits").locator(".ov-limit:visible");
const rings = (page: Page) =>
  cell(page, "limits").locator(".ov-limit-windows:visible");
const fixture = (working: number, idle = false) =>
  `&ade973_height_working=${working}&ade973_height_idle=${Number(idle)}`;

async function open(page: Page, locale: Locale, width: number, query: string) {
  await page.setViewportSize({
    width,
    height: query.includes("ade973_gap") ? 1500 : 1100,
  });
  await page.addInitScript(
    (lang) => localStorage.setItem("ade.ui.language.v1", lang),
    locale,
  );
  await page.goto(`/?project=demo-lotos${query}`);
  await expect(cell(page, "spend").locator("a")).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

async function paint(page: Page) {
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
    const modelsBeside = Math.abs(models.width - deploy.width) < 1;
    const spendBeside = Math.abs(spend.width - deploy.width) < 1;
    const scroller = grid.closest<HTMLElement>(".project-body")!;
    return {
      limits,
      deploy,
      models,
      spend,
      modelsBeside,
      spendBeside,
      bandUnderDeploy: Math.max(0, limits.bottom - deploy.bottom),
      emptyBand: Math.max(
        0,
        limits.bottom -
          (spendBeside
            ? spend.bottom
            : modelsBeside
              ? models.bottom
              : deploy.bottom),
      ),
      scroll: {
        top: scroller.scrollTop,
        max: scroller.scrollHeight - scroller.clientHeight,
        height: scroller.scrollHeight,
      },
    };
  });
}

async function frame(page: Page, info: TestInfo, name: string, capture = true) {
  const boxes = await layout(page);
  console.log(
    "ADE973_FRAME " +
      JSON.stringify({
        name,
        rows: await rows(page).count(),
        quotaRows: await rings(page).count(),
        ...boxes,
      }),
  );
  if (capture) {
    await shot(page, {
      path: info.outputPath(`${info.project.name}-${name}.png`),
      animations: "disabled",
    });
  }
  return boxes;
}

async function pressList(page: Page, before: string, after: string) {
  const get = (name: string) =>
    cell(page, "limits").getByRole("button", { name, exact: true });
  const button = get(before);
  await button.scrollIntoViewIfNeeded();
  const from = (await button.boundingBox())!;
  const scrollBefore = (await layout(page)).scroll;
  await page.mouse.click(from.x + from.width / 2, from.y + from.height / 2);
  const next = get(after);
  await expect(next).toBeVisible();
  await paint(page);
  const to = (await next.boundingBox())!;
  return {
    fromY: from.y,
    toY: to.y,
    delta: to.y - from.y,
    focused: await next.evaluate((node) => node === document.activeElement),
    scrollBefore,
    scrollAfter: (await layout(page)).scroll,
  };
}

async function openExpense(page: Page, locale: Locale) {
  const spend = cell(page, "spend");
  await spend
    .getByRole("button", { name: locales[locale].spend, exact: true })
    .press("Enter");
  await expect(spend.locator(".ov-row-panel")).toBeVisible();
  await spend.scrollIntoViewIfNeeded();
}

const widths = [
  ["ru", 1200],
  ["ru", 1440],
  ["en", 1200],
] as const;
for (const [locale, width] of widths) {
  for (const working of [3, 4]) {
    for (const idle of [false, true]) {
      const label = `${locale}-${width}-${working}-working-${idle ? "idle" : "bare"}`;
      test(`ADE-973 r2 candidate ${label}`, async ({ page }, info) => {
        await open(page, locale, width, fixture(working, idle));
        await expect(rows(page)).toHaveCount(working);
        await expect(rings(page)).toHaveCount(working);
        const packed = idle
          ? working === 4 || width === 1200
          : working === 4 && width === 1200;
        const closed = await frame(page, info, `${label}-expense-closed`);
        expect.soft(closed.spendBeside).toBe(packed);
        await openExpense(page, locale);
        const opened = await frame(page, info, `${label}-expense-open`);
        expect.soft(opened.spendBeside).toBe(packed);
      });
    }
  }
  for (const revision of ["candidate", "main"]) {
    test(`ADE-973 r2 ${revision} ${locale}-${width}-eight`, async ({
      page,
    }, info) => {
      const label = `${revision}-${locale}-${width}-eight`;
      const candidate = revision === "candidate";
      const { all, less, spend } = locales[locale];
      await open(page, locale, width, fixture(3) + "&ade973_eight");
      await expect(rows(page)).toHaveCount(3);
      const folded = await frame(page, info, `${label}-folded`, candidate);
      const opened = await pressList(page, all, less);
      await expect(rows(page)).toHaveCount(8);
      expect(await rings(page).count()).toBeGreaterThanOrEqual(5);
      const unfolded = await frame(page, info, `${label}-unfolded`, candidate);
      const closed = await pressList(page, less, all);
      await expect(rows(page)).toHaveCount(3);
      const refolded = await frame(page, info, `${label}-refolded`, false);
      console.log("ADE973_PRESS " + JSON.stringify({ label, opened, closed }));
      if (!candidate) return;
      expect.soft(folded.modelsBeside).toBe(true);
      expect.soft(folded.spendBeside).toBe(false);
      expect.soft(unfolded.spendBeside).toBe(true);
      expect.soft(refolded.spendBeside).toBe(false);
      await openExpense(page, locale);
      await frame(page, info, `${label}-folded-expense-open`);
      await cell(page, "spend")
        .getByRole("button", { name: spend, exact: true })
        .press("Enter");
      await expect(cell(page, "spend").locator(".ov-row-panel")).toBeHidden();
      await pressList(page, all, less);
      await openExpense(page, locale);
      await frame(page, info, `${label}-unfolded-expense-open`);
    });
    if (locale === "ru") {
      test(`ADE-973 r2 ${revision} ${locale}-${width}-two-working-gap`, async ({
        page,
      }, info) => {
        await open(page, locale, width, "&ade973_gap");
        await pressList(page, locales.ru.all, locales.ru.less);
        await page.locator(".project-body").evaluate((node) => {
          node.scrollTop = 0;
        });
        await paint(page);
        await frame(page, info, `${revision}-ru-${width}-two-working-gap`);
      });
    }
  }
}

test("ADE-973 r2 candidate quota arrival and loss share one placement", async ({
  browser,
}) => {
  for (const sequence of [
    { name: "successive", phases: [1, 2, 3], expected: "BB SB" },
    { name: "together-and-loss", phases: [3, -1, 3], expected: "BB SS" },
  ]) {
    const page = await browser.newPage();
    try {
      await page.addInitScript(() => {
        const history: string[] = [];
        const sample = () => {
          const rect = (block: string) =>
            document
              .querySelector(`.ov-grid > [data-block="${block}"] > .ov-card`)
              ?.getBoundingClientRect();
          const deploy = rect("deploy");
          const models = rect("models");
          const spend = rect("spend");
          if (deploy && models && spend && deploy.width > 0) {
            const place = (width: number) =>
              Math.abs(width - deploy.width) < 1 ? "S" : "B";
            const state = place(models.width) + place(spend.width);
            if (history.at(-1) !== state) history.push(state);
            document.documentElement.dataset.ade973Placement =
              history.join(" ");
          }
          requestAnimationFrame(sample);
        };
        requestAnimationFrame(sample);
      });
      await open(page, "ru", 1200, fixture(3, true) + "&ade973_sequence");
      const root = page.locator("html");
      await expect(root).toHaveAttribute("data-ade973-placement", "BB");
      await expect(rings(page)).toHaveCount(0);
      for (const phase of sequence.phases) {
        await page.evaluate(
          (detail) =>
            window.dispatchEvent(
              new CustomEvent("probe-ade973-reading", { detail }),
            ),
          phase,
        );
        await expect(rings(page)).toHaveCount(phase < 0 ? 2 : phase);
        await paint(page);
      }
      console.log(
        "ADE973_SEQUENCE " +
          JSON.stringify({
            name: sequence.name,
            history: await root.getAttribute("data-ade973-placement"),
          }),
      );
      await expect(root).toHaveAttribute(
        "data-ade973-placement",
        sequence.expected,
      );
    } finally {
      await page.close();
    }
  }
});
