import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { shot } from "./support/core-build";
import { drawnCards } from "./support/project-cards";

// ADE-10e: the app frame (top bar, sections rail or drawer, projects column)
// and the project page's overview and panels inside ADE-10c's tabs.
function projectUrl(projectId: string, extra = ""): string {
  const data = projectId.startsWith("worst-") ? "data=worst&" : "";
  return `/?${data}project=${projectId}${extra}`;
}

const lotos = "demo-lotos";
const payments = "worst-payments-gateway";
const longName =
  "worst-integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv";

/** Overview blocks in reading order, by their headings. */
const blocks = [
  "ПМ (агент)",
  "Ждёт вас",
  "CI",
  "Лимиты проекта",
  "Worktree",
  "Нагрузка (ПК)",
  "Деплой (сервер)",
  "Модели",
];

/** The button that opens a block in place; it lies under the whole block. */
function opener(page: Page, block: string) {
  return page
    .getByRole("region", { name: block, exact: true })
    .getByRole("button", { name: block, exact: true });
}

async function expectOverviewCardToFit(card: Locator) {
  await expect(card).toBeVisible();
  const clipped = await card.evaluate((element) =>
    [element, ...element.querySelectorAll(".ov-ci-panel, .ov-row-panel")]
      .filter((box) => box.scrollHeight > box.clientHeight)
      .map(
        (box) => `${box.className}: ${box.scrollHeight} > ${box.clientHeight}`,
      ),
  );
  expect(clipped).toEqual([]);
}

function collectErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  return errors;
}

/** The document and every scroll container wider than its visible box. */
function horizontalOverflow(page: Page): Promise<string[]> {
  const width = page.viewportSize()?.width ?? 0;
  return page.evaluate((viewport) => {
    const found: string[] = [];
    const root = document.documentElement;
    const widest = Math.max(root.scrollWidth, window.innerWidth);
    if (widest > viewport) found.push(`document ${widest} > ${viewport}`);
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      const { overflowX } = getComputedStyle(element);
      if (overflowX !== "auto" && overflowX !== "scroll") continue;
      // The project tabs keep one row and scroll sideways on purpose.
      if (element.matches('[role="tablist"]')) continue;
      if (element.scrollWidth > element.clientWidth + 1)
        found.push(
          `${element.tagName.toLowerCase()}.${element.className} ${element.scrollWidth} > ${element.clientWidth}`,
        );
    }
    return found;
  }, width);
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-shell-${name}.png`),
    fullPage: true,
    animations: "disabled",
  });
}

async function openOverview(page: Page, projectId: string, extra = "") {
  await page.goto(projectUrl(projectId, extra));
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(
    page.getByRole("heading", { level: 3, name: "Ждёт вас", exact: true }),
  ).toBeVisible();
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
}

/** Heights that decide whether the overview fits, logged for the CI record. */
function measure(page: Page) {
  return page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>(".pane");
    const grid = document.querySelector<HTMLElement>(".ov-grid");
    const cards = [
      ...document.querySelectorAll<HTMLElement>(".ov-grid > .ov-cell"),
    ].map((card) => {
      const box = card.getBoundingClientRect();
      return `${card.dataset.block ?? ""}:${Math.round(box.top)}+${Math.round(box.height)}`;
    });
    return {
      document: document.documentElement.scrollHeight,
      viewport: window.innerHeight,
      paneScroll: pane?.scrollHeight ?? -1,
      paneClient: pane?.clientHeight ?? -1,
      gridBottom: Math.round(grid?.getBoundingClientRect().bottom ?? -1),
      cards,
    };
  });
}

/**
 * CI text the block shortens or cuts: the stage names and results of the
 * open strip and the headline's stage. A label is cut when a box that clips
 * (a block, a scroll box) ends before the label does.
 */
function cutCiText(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const found: string[] = [];
    const ci = document.querySelector<HTMLElement>(".ov-ci");
    if (!ci) return ["no CI block"];
    const labels = ci.querySelectorAll<HTMLElement>(
      ".ov-stage-name, .ov-stage-detail, .ov-ci-summary",
    );
    for (const label of labels) {
      const text = label.textContent ?? "";
      const box = label.getBoundingClientRect();
      // The text's whole width, laid out beside the label with nothing cut,
      // compared exactly: a fraction of a pixel too narrow already ends it
      // in «…».
      const probe = label.cloneNode(true);
      if (!(probe instanceof HTMLElement)) continue;
      probe.style.cssText =
        "position: absolute; visibility: hidden; inline-size: max-content; max-inline-size: none; overflow: visible";
      label.after(probe);
      const whole = probe.getBoundingClientRect().width;
      probe.remove();
      if (whole > box.width)
        found.push(
          `«${text}» shortened: ${whole.toFixed(2)} in ${box.width.toFixed(2)}`,
        );
      let top = 0;
      let bottom = window.innerHeight;
      for (let up = label.parentElement; up; up = up.parentElement) {
        const style = getComputedStyle(up);
        if (style.overflowX === "visible" && style.overflowY === "visible")
          continue;
        const clip = up.getBoundingClientRect();
        top = Math.max(top, clip.top);
        bottom = Math.min(bottom, clip.bottom);
      }
      if (box.top < top - 1 || box.bottom > bottom + 1)
        found.push(
          `«${text}» cut: ${Math.round(box.top)}-${Math.round(box.bottom)} in ${Math.round(top)}-${Math.round(bottom)}`,
        );
    }
    return found;
  });
}

/**
 * Where the element is out of view: past its block's outline, a box that
 * clips (a scroll box) or the window. Empty when all of it shows. A scroll
 * box clips at its padding edge, its scroll bars excluded; 1 px allows for
 * scroll offsets rounded to whole pixels, as in `cutCiText`.
 */
function cutOff(target: Locator): Promise<string[]> {
  return target.evaluate((element) => {
    let top = 0;
    let bottom = window.innerHeight;
    let left = 0;
    let right = window.innerWidth;
    const card = element.closest(".ov-card");
    if (card) {
      const outline = card.getBoundingClientRect();
      top = outline.top;
      bottom = outline.bottom;
      left = outline.left;
      right = outline.right;
    }
    for (let up = element.parentElement; up; up = up.parentElement) {
      const style = getComputedStyle(up);
      if (style.display === "contents") continue;
      if (style.overflowX === "visible" && style.overflowY === "visible")
        continue;
      const clip = up.getBoundingClientRect();
      const clipTop = clip.top + up.clientTop;
      const clipLeft = clip.left + up.clientLeft;
      top = Math.max(top, clipTop);
      bottom = Math.min(bottom, clipTop + up.clientHeight);
      left = Math.max(left, clipLeft);
      right = Math.min(right, clipLeft + up.clientWidth);
    }
    const box = element.getBoundingClientRect();
    const out =
      box.top < top - 1 ||
      box.bottom > bottom + 1 ||
      box.left < left - 1 ||
      box.right > right + 1;
    return out
      ? [
          `${box.top.toFixed(1)}-${box.bottom.toFixed(1)} × ${box.left.toFixed(1)}-${box.right.toFixed(1)} shows in ${top.toFixed(1)}-${bottom.toFixed(1)} × ${left.toFixed(1)}-${right.toFixed(1)}`,
        ]
      : [];
  });
}

/**
 * Each status badge on the overview with the contrast of its text against
 * what is drawn under it: the badge's own tint over the block, composited.
 */
function badgeContrast(page: Page) {
  return page.evaluate(() => {
    const context = document
      .createElement("canvas")
      .getContext("2d", { willReadFrequently: true });
    if (!context) throw new Error("no canvas");
    /**
     * A computed colour as sRGB 0-255 and alpha 0-1: `rgb()` and `rgba()`,
     * `color(srgb …)` (what `color-mix` computes to), else through a canvas.
     */
    const parse = (css: string): [number, number, number, number] => {
      const values = (css.match(/-?\d*\.?\d+(?:e-?\d+)?/gi) ?? []).map(Number);
      const [r = 0, g = 0, b = 0, a = 1] = values;
      if (css.startsWith("rgb")) return [r, g, b, a];
      if (css.startsWith("color(srgb ")) return [r * 255, g * 255, b * 255, a];
      context.fillStyle = "rgb(1 2 3)";
      const before = context.fillStyle;
      context.fillStyle = css;
      if (context.fillStyle === before)
        throw new Error(`colour not read: ${css}`);
      context.clearRect(0, 0, 1, 1);
      context.fillRect(0, 0, 1, 1);
      const [cr = 0, cg = 0, cb = 0, ca = 0] = context.getImageData(
        0,
        0,
        1,
        1,
      ).data;
      return [cr, cg, cb, ca / 255];
    };
    const over = (
      top: [number, number, number, number],
      under: [number, number, number],
    ): [number, number, number] => [
      top[0] * top[3] + under[0] * (1 - top[3]),
      top[1] * top[3] + under[1] * (1 - top[3]),
      top[2] * top[3] + under[2] * (1 - top[3]),
    ];
    const luminance = ([r, g, b]: [number, number, number]) => {
      const linear = (channel: number) => {
        const value = channel / 255;
        return value <= 0.04045
          ? value / 12.92
          : ((value + 0.055) / 1.055) ** 2.4;
      };
      return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
    };
    return [...document.querySelectorAll<HTMLElement>(".ov .ov-badge")].map(
      (badge) => {
        const layers: [number, number, number, number][] = [];
        for (let up: HTMLElement | null = badge; up; up = up.parentElement) {
          const layer = parse(getComputedStyle(up).backgroundColor);
          if (layer[3] > 0) layers.push(layer);
          if (layer[3] >= 1) break;
        }
        let under: [number, number, number] = [0, 0, 0];
        for (const layer of layers.reverse()) under = over(layer, under);
        const text = over(parse(getComputedStyle(badge).color), under);
        const light = Math.max(luminance(text), luminance(under));
        const dark = Math.min(luminance(text), luminance(under));
        return {
          badge: badge.textContent ?? "",
          ratio: Math.round(((light + 0.05) / (dark + 0.05)) * 100) / 100,
        };
      },
    );
  });
}

// ADE-206, the PM's read at 1200px, the owner's window width: the projects
// list beside the overview keeps every branch whole, and CI keeps its own
// height beside a taller «Лимиты проекта».
for (const viewport of [
  { width: 1024, height: 768 },
  { width: 1200, height: 800 },
]) {
  test.describe(`Overview beside the projects list at ${String(viewport.width)}px`, () => {
    test.use({ viewport });

    test("every project card shows its branch and state whole", async ({
      page,
    }) => {
      await openOverview(page, "demo-lotos");
      const list = page.getByRole("list", { name: "Список проектов" });
      await expect(list.locator(".project-item")).toHaveCount(4);
      const cut = await list.locator(".project-item").evaluateAll((items) =>
        items.flatMap((item) =>
          [".project-item-branch", ".project-item-state"].flatMap(
            (selector) => {
              const part = item.querySelector(selector);
              return part && part.scrollWidth > part.clientWidth
                ? [
                    `${item.querySelector(".project-item-name")?.textContent ?? ""}: ${part.textContent ?? ""} ${String(part.scrollWidth)} > ${String(part.clientWidth)}`,
                  ]
                : [];
            },
          ),
        ),
      );
      expect(cut, "branches and states cut in the projects list").toEqual([]);
    });

    // The PM's read of the limits beside CI is at 1200px.
    if (viewport.width === 1200)
      test("CI keeps its own height and an account's windows share a row", async ({
        page,
      }) => {
        await openOverview(page, "demo-lotos");
        const ci = page.locator('.ov-cell[data-block="ci"] > .ov-card');
        await expect(ci).toBeVisible();
        // The space under the card's last child, past its padding and border.
        const spare = await ci.evaluate((card) => {
          const style = getComputedStyle(card);
          const bottoms = [...card.children]
            .filter((child) => {
              const own = getComputedStyle(child);
              return (
                own.display !== "none" &&
                own.position !== "absolute" &&
                own.position !== "fixed"
              );
            })
            .map((child) => child.getBoundingClientRect().bottom);
          return (
            card.getBoundingClientRect().bottom -
            (Math.max(...bottoms) +
              Number.parseFloat(style.paddingBottom) +
              Number.parseFloat(style.borderBottomWidth))
          );
        });
        expect(spare, "CI card height past its content").toBeLessThanOrEqual(1);

        const rows = await page
          .getByRole("region", { name: "Лимиты проекта" })
          .locator("[data-account]")
          .evaluateAll((accounts) =>
            accounts.map((account) => ({
              account: account.getAttribute("data-account") ?? "",
              tops: [...account.querySelectorAll(".ov-limit-window")].map(
                (window) => Math.round(window.getBoundingClientRect().top),
              ),
            })),
          );
        const pairs = rows.filter((row) => row.tops.length === 2);
        expect(pairs.length, "accounts with two windows").toBeGreaterThan(0);
        for (const { account, tops } of pairs)
          expect(
            Math.abs((tops[0] ?? 0) - (tops[1] ?? 0)),
            `${account}: both windows on one row`,
          ).toBeLessThanOrEqual(1);
      });
  });
}

test.describe("Overview at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("«Обзор» fits when collapsed and grows when expanded", async ({
    page,
  }, info) => {
    const errors = collectErrors(page);
    for (const { projectId, name } of [
      { projectId: lotos, name: "overview" },
      { projectId: payments, name: "worst-overview" },
      { projectId: longName, name: "worst-long-name" },
    ]) {
      await openOverview(page, projectId);
      for (const block of blocks)
        await expect(
          page.getByRole("heading", { level: 3, name: block, exact: true }),
        ).toBeVisible();
      await capture(page, info, name);
      const layout = await measure(page);
      console.log(`${info.project.name} ${name} ${JSON.stringify(layout)}`);
      // Soft, so one run measures and captures every dataset.
      expect.soft(layout.document, `${name}: document height`).toBe(900);
      expect
        .soft(layout.gridBottom, `${name}: overview bottom`)
        .toBeLessThanOrEqual(900);
      expect
        .soft(layout.paneScroll, `${name}: the pane does not scroll`)
        .toBeLessThanOrEqual(layout.paneClient + 1);
    }

    for (const { projectId, name, open } of [
      { projectId: lotos, name: "ci-expanded", open: ["CI"] },
      {
        projectId: payments,
        name: "worst-expanded",
        open: ["CI", "Деплой (сервер)"],
      },
      {
        projectId: longName,
        name: "worst-long-expanded",
        open: ["CI", "Деплой (сервер)"],
      },
    ]) {
      await openOverview(page, projectId);
      for (const block of open) {
        await opener(page, block).click();
        await expect(opener(page, block)).toHaveAttribute(
          "aria-expanded",
          "true",
        );
        await expectOverviewCardToFit(
          page.getByRole("region", { name: block, exact: true }),
        );
      }
      await capture(page, info, name);
      const expanded = await measure(page);
      console.log(`${info.project.name} ${name} ${JSON.stringify(expanded)}`);
      expect.soft(expanded.document, `${name}: document height`).toBe(900);
    }
    expect(errors, "browser console errors and uncaught exceptions").toEqual(
      [],
    );
  });
});

test.describe("CI block at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("heads with main's latest run and opens in place", async ({
    page,
  }, info) => {
    const ci = () => page.getByRole("region", { name: "CI", exact: true });
    const headline = () => ci().locator(".ov-ci-headline");
    const stages = () => ci().getByRole("list", { name: "Этапы прогона" });
    const live = () => ci().locator(".ov-live-runs > li");

    await openOverview(page, lotos);
    await expect(headline()).toContainText("main #318");
    await expect(headline()).toContainText("успешно");
    await expect(headline()).toContainText("за 3 мин 12 с");
    await expect(headline()).toContainText("ещё 2 идут");
    await expect(stages()).toHaveCount(0);

    const button = opener(page, "CI");
    await expect(button).toHaveAttribute("aria-expanded", "false");
    await button.focus();
    await page.keyboard.press("Enter");
    await expect(button).toHaveAttribute("aria-expanded", "true");
    await expect(stages().getByRole("listitem")).toHaveCount(4);
    await expect(live()).toHaveCount(2);
    await expect(live().first()).toContainText("f-418-dark-theme");
    await expect(live().first()).toContainText("unit, шаг 2 из 4");
    await capture(page, info, "ci-open");
    await page.keyboard.press("Space");
    await expect(button).toHaveAttribute("aria-expanded", "false");
    await expect(stages()).toHaveCount(0);

    // Worst case: main's run heads even when a branch ran later.
    await openOverview(page, payments);
    await expect(headline()).toContainText("main #4820");
    await expect(headline()).toContainText("упал на unit");
    await expect(headline()).toContainText("ещё 7 идут");
    await expect(opener(page, "CI")).toHaveAttribute("aria-expanded", "false");
    const limits = page.getByRole("region", {
      name: "Лимиты проекта",
      exact: true,
    });
    await expect
      .poll(
        async () => {
          // ADE-206: the CI column, CI and the rows moved up under it in its
          // columns (Worktree, Нагрузка, Деплой), beside the limits.
          const [columnBottom, limitsBox] = await Promise.all([
            page.evaluate(() => {
              const cells = [
                ...document.querySelectorAll<HTMLElement>(
                  ".ov-grid > .ov-cell",
                ),
              ].map((cell) => ({
                block: cell.dataset.block,
                box: cell.getBoundingClientRect(),
              }));
              const ciCell = cells.find((cell) => cell.block === "ci")?.box;
              if (!ciCell) return null;
              return Math.max(
                ...cells
                  .filter(
                    ({ box }) =>
                      Math.abs(box.left - ciCell.left) <= 1 &&
                      Math.abs(box.width - ciCell.width) <= 1 &&
                      box.top >= ciCell.top,
                  )
                  .map(({ box }) => box.bottom),
              );
            }),
            limits.boundingBox(),
          ]);
          if (columnBottom === null || !limitsBox) return Infinity;
          return Math.abs(columnBottom - limitsBox.y - limitsBox.height);
        },
        {
          message:
            "The collapsed CI column (CI and the rows under it) and project limits end at the same height",
        },
      )
      .toBeLessThanOrEqual(1);
    await opener(page, "CI").click();
    await expect(
      ci().locator('.ov-stage[data-status="failed"] .ov-stage-detail'),
    ).toHaveText("1 287/1 290");
    await expect(live()).toHaveCount(5);
    await ci().getByRole("button", { name: "Показать все (7)" }).click();
    await expect(live()).toHaveCount(7);
    await expectOverviewCardToFit(ci());
    await ci().getByRole("button", { name: "Свернуть", exact: true }).click();
    await expect(live()).toHaveCount(5);
    await ci().getByRole("link", { name: "Все прогоны" }).click();
    await expect(
      page.getByRole("tab", { name: "CI", exact: true }),
    ).toHaveAttribute("aria-selected", "true");
    await expect(page).toHaveURL(/[?&]tab=ci(&|$)/);
  });

  test(
    "«Все прогоны» lists every run going now in the CI tab",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const ci = page.getByRole("region", { name: "CI", exact: true });
      await openOverview(page, payments);
      await opener(page, "CI").click();
      await expect(ci.locator(".ov-live-runs > li")).toHaveCount(5);
      await ci.getByRole("link", { name: "Все прогоны" }).click();
      const going = page
        .getByRole("tabpanel", { name: "CI", exact: true })
        .getByRole("list", { name: "Идут сейчас", exact: true })
        .getByRole("listitem");
      await expect(going, "every run going now, on every branch").toHaveCount(
        7,
      );
      await expect(going.first()).toContainText("#4829");
      await expect(going.last()).toContainText("#4823");
    },
  );

  test("an open CI block keeps its stages and runs whole", async ({
    page,
  }, info) => {
    // The long-named worst project: two accounts in Лимиты, so the row is
    // low. payments-gateway: five stages and five live runs; with Деплой open
    // every row of the grid is at its least height.
    for (const { projectId, stages, live, name } of [
      { projectId: longName, stages: 4, live: 0, name: "ci-long-open" },
      { projectId: payments, stages: 5, live: 5, name: "worst-runs-in-view" },
    ]) {
      const ci = page.getByRole("region", { name: "CI", exact: true });
      await openOverview(page, projectId);
      await opener(page, "CI").click();
      await expect(opener(page, "CI")).toHaveAttribute("aria-expanded", "true");
      await expect(
        ci.getByRole("list", { name: "Этапы прогона" }).getByRole("listitem"),
      ).toHaveCount(stages);
      await ci.scrollIntoViewIfNeeded();
      expect.soft(await cutCiText(page), `${name}: CI open`).toEqual([]);
      await opener(page, "Деплой (сервер)").click();
      await expect(opener(page, "Деплой (сервер)")).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      await ci.scrollIntoViewIfNeeded();
      if (projectId === longName) await capture(page, info, name);
      expect
        .soft(await cutCiText(page), `${name}: CI and Деплой open`)
        .toEqual([]);

      await expectOverviewCardToFit(ci);
      // The overview pane can bring every run and the link into view.
      const rows = ci.locator(".ov-live-runs > li");
      await expect(rows).toHaveCount(live);
      for (let index = 0; index < live; index++) {
        const row = rows.nth(index);
        await row.scrollIntoViewIfNeeded();
        expect
          .soft(await cutOff(row), `${name}: live run ${String(index + 1)}`)
          .toEqual([]);
      }
      const all = ci.getByRole("link", { name: "Все прогоны" });
      await all.scrollIntoViewIfNeeded();
      expect.soft(await cutOff(all), `${name}: «Все прогоны»`).toEqual([]);
      if (projectId === payments) await capture(page, info, name);
      const fit = await measure(page);
      console.log(`${info.project.name} ${name} ${JSON.stringify(fit)}`);
      expect.soft(fit.document, `${name}: document height`).toBe(900);
    }
  });

  test("status badges keep 4.5:1 against what they are drawn on", async ({
    page,
  }) => {
    for (const projectId of [lotos, payments, longName]) {
      await openOverview(page, projectId);
      const badges = await badgeContrast(page);
      expect(badges.length, `${projectId}: badges`).toBeGreaterThan(0);
      for (const { badge, ratio } of badges)
        expect
          .soft(ratio, `${projectId}: «${badge}»`)
          .toBeGreaterThanOrEqual(4.5);
    }
  });
});

test.describe("Деплой at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("shows only a set-up deploy; «Скрыть» removes it, Настройки brings it back", async ({
    page,
  }, info) => {
    const heading = () =>
      page.getByRole("heading", {
        level: 3,
        name: "Деплой (сервер)",
        exact: true,
      });
    // No deploy set up (Гранит): nothing on the overview.
    await openOverview(page, "demo-granit");
    await expect(heading()).toHaveCount(0);
    await expect(page.locator(".ov")).not.toContainText("Деплой");

    await openOverview(page, payments);
    await expect(heading()).toBeVisible();
    await opener(page, "Деплой (сервер)").click();
    await page.getByRole("button", { name: "Скрыть блок «Деплой»" }).click();
    await expect(heading()).toHaveCount(0);
    await expect(page.locator(".ov")).not.toContainText("Деплой");
    await expect(
      page.getByRole("tab", { name: "Обзор", exact: true }),
    ).toBeFocused();
    await capture(page, info, "deploy-hidden");

    await page.getByRole("tab", { name: "Настройки", exact: true }).click();
    const show = page.getByRole("switch", {
      name: "Показывать деплой на обзоре",
    });
    await expect(show).not.toBeChecked();
    await show.check();
    await page.getByRole("tab", { name: "Обзор", exact: true }).click();
    await expect(heading()).toBeVisible();
  });
});

test.describe("Blocks that open in place at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("hover and focus follow the block's rounded outline", async ({
    page,
  }, info) => {
    await openOverview(page, payments);
    for (const block of ["CI", "Деплой (сервер)"]) {
      const button = opener(page, block);
      const shape = () =>
        button.evaluate((hit) => {
          const card = hit.parentElement;
          if (!card) throw new Error("no block");
          const outer = card.getBoundingClientRect();
          const inner = hit.getBoundingClientRect();
          const cardStyle = getComputedStyle(card);
          const hitStyle = getComputedStyle(hit);
          const border = Number.parseFloat(cardStyle.borderTopWidth);
          return {
            gaps: [
              inner.left - outer.left,
              inner.top - outer.top,
              outer.right - inner.right,
              outer.bottom - inner.bottom,
            ].map((gap) => Math.round(gap - border)),
            curve:
              Number.parseFloat(hitStyle.borderTopLeftRadius) +
              border -
              Number.parseFloat(cardStyle.borderTopLeftRadius),
            background: hitStyle.backgroundColor,
            ring: {
              style: hitStyle.outlineStyle,
              width: Number.parseFloat(hitStyle.outlineWidth),
              outside: Number.parseFloat(hitStyle.outlineOffset) - border,
            },
          };
        });
      const resting = await shape();
      expect(
        resting.gaps,
        `${block}: the button covers the whole block`,
      ).toEqual([0, 0, 0, 0]);
      expect(resting.curve, `${block}: on the block's own curve`).toBe(0);

      // Hovering the block's text tints the whole block.
      const text = page
        .getByRole("region", { name: block, exact: true })
        .locator(block === "CI" ? ".ov-ci-headline" : ".ov-deploy-summary");
      const box = await text.boundingBox();
      if (!box) throw new Error(`no text box in ${block}`);
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      const hovered = await shape();
      expect(hovered.background, `${block}: hover tint`).not.toBe(
        resting.background,
      );
      await page.mouse.move(1, 1);

      await button.focus();
      await page.keyboard.press("Shift+Tab");
      await page.keyboard.press("Tab");
      await expect(button).toBeFocused();
      const focused = await shape();
      expect(focused.ring.style, `${block}: focus ring`).toBe("solid");
      expect(focused.ring.width).toBeGreaterThanOrEqual(2);
      expect(focused.ring.outside, `${block}: ring outside the border`).toBe(2);
      await capture(page, info, `focus-${block === "CI" ? "ci" : "deploy"}`);
    }
  });
});

test.describe("Overview layout at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  // A legacy layout for Лотос: CI first, both usage cards hidden,
  // and an id the registry no longer knows.
  const key = `ade.ui.overview.v1:${lotos}`;
  const stored = JSON.stringify({
    order: [
      "ci",
      "pm",
      "waiting",
      "limits",
      "worktree",
      "load",
      "deploy",
      "spend",
      "models",
      "gone",
    ],
    hidden: ["models", "spend"],
    span: {},
  });
  const cells = (page: Page) =>
    page
      .locator(".ov-grid > .ov-cell")
      .evaluateAll((items) =>
        items.map((item) => item.getAttribute("data-block")),
      );
  const models = (page: Page) =>
    page.getByRole("heading", {
      level: 3,
      name: "Модели",
      exact: true,
    });

  const spend = (page: Page) =>
    page.getByRole("heading", { level: 3, name: /^Расход/ });

  test("a stored layout renders in its order with a block hidden", async ({
    page,
  }, info) => {
    await page.addInitScript(
      ([name, value]) => localStorage.setItem(name ?? "", value ?? ""),
      [key, stored],
    );
    await openOverview(page, lotos);
    expect(await cells(page)).toEqual([
      "ci",
      "pm",
      "waiting",
      "limits",
      "worktree",
      "load",
      "deploy",
    ]);
    await expect(models(page)).toHaveCount(0);
    await expect(spend(page)).toHaveCount(0);
    const box = async (name: string) => {
      const found = await page
        .getByRole("region", { name, exact: true })
        .boundingBox();
      if (!found) throw new Error(`no box for ${name}`);
      return found;
    };
    const ci = await box("CI");
    const pm = await box("ПМ (агент)");
    expect(
      ci.y + ci.height,
      "CI stands above the PM block",
    ).toBeLessThanOrEqual(pm.y);
    await capture(page, info, "layout-stored");
  });

  test("ADE-1149 a new layout with only Usage hidden survives reload", async ({
    page,
  }) => {
    await openOverview(page, lotos);
    await expect(spend(page)).toBeVisible();
    const visible = await cells(page);
    await page.evaluate(
      ([name, order]) => {
        localStorage.setItem(
          name,
          JSON.stringify({ version: 2, order, hidden: ["spend"], span: {} }),
        );
      },
      [key, visible] as const,
    );
    await page.reload();
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect(page.locator('.ov-cell[data-block="load"]')).toBeVisible();
    await expect(spend(page)).toHaveCount(0);
    expect(await cells(page)).toEqual(visible.filter((id) => id !== "spend"));
  });

  test("«Сбросить расположение» restores the default", async ({ page }) => {
    await page.addInitScript(
      ([name, value]) => localStorage.setItem(name ?? "", value ?? ""),
      [key, stored],
    );
    await openOverview(page, lotos);
    await expect(models(page)).toHaveCount(0);
    await expect(spend(page)).toHaveCount(0);

    await page.getByRole("tab", { name: "Настройки", exact: true }).click();
    await page.getByRole("button", { name: "Сбросить расположение" }).click();
    await page.getByRole("tab", { name: "Обзор", exact: true }).click();
    await expect(models(page)).toHaveCount(0);
    await expect(spend(page)).toBeVisible();
    expect(await cells(page)).toEqual([
      "pm",
      "waiting",
      "ci",
      "limits",
      "worktree",
      "load",
      "spend",
      "deploy",
    ]);
    expect(await page.evaluate((name) => localStorage.getItem(name), key)).toBe(
      null,
    );
  });
});

test.describe("PM block at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("flags the agents that hold work up", async ({ page }) => {
    const pm = () =>
      page.getByRole("region", { name: "ПМ (агент)", exact: true });
    const flags = () =>
      pm().getByRole("list", { name: "Агенты, которые держат работу" });
    await openOverview(page, lotos);
    await expect(pm()).toContainText("Claude · Opus 5.5");
    await expect(flags()).toHaveCount(0);

    await openOverview(page, payments);
    for (const flag of [
      "завис: 1",
      "остановлен: 1",
      "лимит исчерпан: 1",
      "нет аккаунта: 1",
    ])
      await expect(flags()).toContainText(flag);
  });
});

test.describe("Overview at 390px", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });

  test("stacks in one column with PM, Ждёт вас and CI first", async ({
    page,
  }, info) => {
    await openOverview(page, lotos);
    const boxes: {
      name: string;
      x: number;
      y: number;
      width: number;
      height: number;
    }[] = [];
    for (const name of blocks) {
      const heading = page.getByRole("heading", {
        level: 3,
        name,
        exact: true,
      });
      const card = page.locator(".ov-card").filter({ has: heading }).first();
      const box = await card.boundingBox();
      expect(box, name).not.toBeNull();
      if (box) boxes.push({ name, ...box });
    }
    const [first] = boxes;
    for (const box of boxes) {
      expect(
        Math.abs(box.x - (first?.x ?? 0)),
        `${box.name} column`,
      ).toBeLessThan(2);
      expect(
        Math.abs(box.width - (first?.width ?? 0)),
        `${box.name} width`,
      ).toBeLessThan(2);
    }
    for (let index = 1; index < boxes.length; index++) {
      const above = boxes[index - 1];
      const below = boxes[index];
      expect(
        (below?.y ?? 0) >= (above?.y ?? 0) + (above?.height ?? 0) - 1,
        `${below?.name} below ${above?.name}`,
      ).toBe(true);
    }
    expect(await horizontalOverflow(page)).toEqual([]);
    await capture(page, info, "overview");

    await opener(page, "CI").click();
    // The CI tab, rendered while hidden, has its own «Идут сейчас».
    await page
      .getByRole("region", { name: "CI", exact: true })
      .getByText("Идут сейчас")
      .scrollIntoViewIfNeeded();
    await expectOverviewCardToFit(
      page.getByRole("region", { name: "CI", exact: true }),
    );
    await capture(page, info, "ci-expanded");

    await openOverview(page, payments);
    expect(await horizontalOverflow(page)).toEqual([]);
    await capture(page, info, "worst-overview");
    await opener(page, "Деплой (сервер)").click();
    await opener(page, "CI").click();
    expect(await horizontalOverflow(page)).toEqual([]);
    await capture(page, info, "worst-expanded");
  });
});

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;
  test.describe(`Project tabs at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: phone,
    });

    test("Overview card details and revealed list rows fit in place", async ({
      page,
    }) => {
      await openOverview(page, lotos);
      const grid = page.locator(".ov-grid");
      for (const area of [
        "ci",
        "worktree",
        "load",
        "deploy",
        "models",
        "spend",
      ]) {
        const card = grid.locator(`.ov-${area}`);
        const button = card.locator(".ov-disclosure-hit");
        await button.focus();
        await button.press("Enter");
        await expect(button).toHaveAttribute("aria-expanded", "true");
        await expectOverviewCardToFit(card);
        await button.press("Enter");
      }

      const limits = grid.locator(".ov-limits");
      const accounts = limits.locator("[data-account]:visible");
      await expect(accounts).toHaveCount(3);
      await limits.getByRole("button", { name: "Показать все (4)" }).click();
      await expect(accounts).toHaveCount(4);
      await expectOverviewCardToFit(limits);
      await limits
        .getByRole("button", { name: "Свернуть", exact: true })
        .click();
      await expect(accounts).toHaveCount(3);

      await openOverview(page, payments);
      const messages = limits.locator(".ov-limit-text");
      await expect(messages.first()).toContainText("Без запущенной сессии");
      const clipped = await messages.evaluateAll((items) =>
        items
          .filter(
            (item) =>
              item.scrollWidth > item.clientWidth ||
              item.scrollHeight > item.clientHeight,
          )
          .map((item) => item.textContent),
      );
      expect(clipped).toEqual([]);
    });

    test("Код, Worktree, CI and Настройки show their panels", async ({
      page,
    }, info) => {
      const errors = collectErrors(page);
      await openOverview(page, lotos);
      const tabs = page.getByRole("tablist", { name: "Разделы проекта" });
      for (const { tab, check, name } of [
        { tab: "Код", check: "/home/user/project/lotos", name: "code" },
        { tab: "Worktree", check: "f-412-payment-screen", name: "worktree" },
        { tab: "CI", check: "Прогоны основной ветки", name: "ci" },
        {
          tab: "Настройки",
          check: "Показывать деплой на обзоре",
          name: "settings",
        },
      ]) {
        const button = tabs.getByRole("tab", { name: tab, exact: true });
        await button.click();
        await expect(button).toHaveAttribute("aria-selected", "true");
        const panel = page.getByRole("tabpanel", { name: tab, exact: true });
        await expect(
          panel.getByRole("heading", { level: 3, name: tab, exact: false }),
        ).toBeVisible();
        await expect(panel).toContainText(check);
        expect(await horizontalOverflow(page)).toEqual([]);
        await capture(page, info, name);
      }
      expect(errors, "browser console errors and uncaught exceptions").toEqual(
        [],
      );
    });
  });
}

for (const { width, height } of [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
]) {
  test.describe(`Project tab bar at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: true,
      hasTouch: true,
    });

    test("the seven tabs keep one row", async ({ page }, info) => {
      await openOverview(page, lotos);
      const list = page.getByRole("tablist", { name: "Разделы проекта" });
      const tabs = list.getByRole("tab");
      await expect(tabs).toHaveCount(7);
      const listBox = await list.boundingBox();
      const tabBox = await tabs.first().boundingBox();
      expect(listBox).not.toBeNull();
      expect(tabBox).not.toBeNull();
      // One row: the list is about one tab high (plus a thin scrollbar).
      expect(
        listBox?.height ?? 0,
        `tab list ${String(listBox?.height)} px, a tab ${String(tabBox?.height)} px`,
      ).toBeLessThan((tabBox?.height ?? 0) * 1.5);
      const tops = await tabs.evaluateAll((elements) =>
        elements.map((element) =>
          Math.round(element.getBoundingClientRect().top),
        ),
      );
      expect(new Set(tops).size, `tab tops ${tops.join(", ")}`).toBe(1);
      await capture(page, info, "tabs");
    });
  });
}

test.describe("Frame keyboard at 1440px", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("top bar and rail are reachable by Tab with a focus ring", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    // The browser is not a window: no window buttons (ADE-19).
    await expect(page.locator(".window-controls")).toHaveCount(0);
    const reached: { name: string; ring: boolean }[] = [];
    for (let step = 0; step < 40; step++) {
      await page.keyboard.press("Tab");
      const focused = await page.evaluate(() => {
        const element = document.activeElement;
        if (!(element instanceof HTMLElement)) return null;
        const style = getComputedStyle(element);
        return {
          name:
            element instanceof HTMLInputElement
              ? `input:${element.type}`
              : (element.getAttribute("aria-label") ??
                (element.textContent ?? "").trim()),
          ring:
            element.matches(":focus-visible") &&
            style.outlineStyle !== "none" &&
            Number.parseFloat(style.outlineWidth) >= 2,
          project: element.hasAttribute("data-project-id"),
        };
      });
      if (!focused || focused.project) break;
      reached.push({ name: focused.name, ring: focused.ring });
    }
    const names = reached.map((entry) => entry.name);
    const expected = [
      "Поиск и команды",
      "Проекты",
      "Агенты",
      "Обзор",
      "Лимиты",
      "Ресурсы",
      "Локальные модели",
      "Настройки",
    ];
    const positions = expected.map((name) => names.indexOf(name));
    expect(positions, `Tab order ${names.join(" | ")}`).not.toContain(-1);
    expect([...positions].sort((a, b) => a - b)).toEqual(positions);
    await expect(
      page.getByRole("button", { name: "Голосовой ввод" }),
    ).toBeHidden();
    await expect(
      page.getByRole("button", { name: "Уведомления: есть новые" }),
    ).toBeHidden();
    await expect(page.locator(".user-row")).toBeHidden();
    expect(
      reached.filter((entry) => !entry.ring).map((entry) => entry.name),
      "controls without a focus ring",
    ).toEqual([]);

    // ADE-281: the palette finds a project by the start of its name.
    await page.keyboard.press("Control+K");
    const commands = page.getByRole("combobox", { name: "Поиск и команды" });
    await expect(commands).toBeFocused();
    await commands.fill("гран");
    const found = page
      .getByRole("group", { name: "Проекты", exact: true })
      .getByRole("option");
    // One result, named by the project; its chip and detail describe it.
    await expect(found).toHaveCount(1);
    await expect(found).toHaveAccessibleName("Гранит");
    await page.keyboard.press("Escape");
    await expect(commands).toBeHidden();

    // A section link opens its page and focuses its title.
    await page
      .getByRole("navigation", { name: "Разделы" })
      .getByRole("link", { name: "Лимиты" })
      .click();
    await expect(page).toHaveURL(/[?&]section=limits(&|$)/);
    await expect(
      page.getByRole("heading", { level: 2, name: "Лимиты" }),
    ).toBeFocused();
    await page.goBack();
    await expect(
      page.getByRole("heading", { level: 2, name: "Проекты", exact: true }),
    ).toBeVisible();
  });
});

for (const width of [320, 390, 768, 1440]) {
  test.describe(`Projects column at ${width}px`, () => {
    test.use({ viewport: { width, height: 900 } });

    test("every project card has the same height in the worst case", async ({
      page,
    }, info) => {
      await page.goto("/?data=worst");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const list = page.getByRole("list", { name: "Список проектов" });
      await expect(list.getByRole("listitem")).toHaveCount(40);
      const rows = await list.locator(".project-item").evaluateAll((items) =>
        items.map((item) => {
          const line = (selector: string) => {
            const element = item.querySelector(selector);
            if (!(element instanceof HTMLElement)) return null;
            return {
              height: element.getBoundingClientRect().height,
              lines: Math.round(
                element.getBoundingClientRect().height /
                  Number.parseFloat(getComputedStyle(element).lineHeight),
              ),
            };
          };
          // ADE-851: what the card's line has left when the branch and the
          // state stand on one; below zero, they do not both fit. Each is
          // measured by what it holds, on one line: a stretched box would
          // hide the room beside it. The joint is absolute, so it adds nothing.
          const spare = () => {
            const row = item.querySelector<HTMLElement>(".project-item-line")!;
            const held = (selector: string) => {
              const element = row.querySelector<HTMLElement>(selector)!;
              const style = element.getAttribute("style");
              element.style.flex = "none";
              element.style.minWidth = "0";
              element.style.maxWidth = "none";
              element.style.width = "max-content";
              const width = element.getBoundingClientRect().width;
              if (style === null) element.removeAttribute("style");
              else element.setAttribute("style", style);
              return width;
            };
            return (
              row.clientWidth -
              held(".project-item-branch") -
              Number.parseFloat(getComputedStyle(row).columnGap) -
              held(".project-item-agent")
            );
          };
          return {
            name: item.querySelector(".project-item-name")?.textContent ?? "",
            spare: spare(),
            height: Math.round(item.getBoundingClientRect().height * 2) / 2,
            nameLines: line(".project-item-name")?.lines,
            // ADE-73 (d): the branch and agent line took the path's place.
            agentLines: line(".project-item-line")?.lines,
            countLines: line(".project-item-counts")?.lines,
          };
        }),
      );
      // ADE-622: a long state takes more lines, and none of it is cut. Cards
      // with as many lines keep one height (ADE-851: at every width).
      const lines = new Set(rows.map((row) => row.agentLines));
      const sizes = new Set(
        rows.map((row) => `${String(row.agentLines)}: ${String(row.height)}`),
      );
      expect(
        [...sizes],
        `card heights: ${rows.map((row) => `${row.name}=${row.height}`).join(", ")}`,
      ).toHaveLength(lines.size);
      const drawn = await drawnCards(list.locator(".project-item"));
      expect(drawn.filter(({ cut }) => cut.length)).toEqual([]);
      expect(
        rows.filter((row) => row.nameLines !== 1 || row.countLines !== 1),
        "rows with a line that is not exactly one line",
      ).toEqual([]);
      // ADE-851: no card takes a second line without need. A pixel is left
      // for the rounding of the two widths.
      expect(
        rows.filter((row) => row.agentLines! > 1 && row.spare >= 1),
        "cards with room for branch and state on one line, drawn on more",
      ).toEqual([]);
      if (width === 390)
        expect(
          rows.filter((row) => row.agentLines! > 2),
          "cards of more than two lines",
        ).toEqual([]);

      // ADE-73 (d): the card names the branch and the agent; the whole
      // path, however long, is in its tooltip.
      const northwind = list.locator(".project-item", {
        hasText: "northwind-industries-holdings-customer-portal-monorepo",
      });
      await expect(northwind).toHaveAttribute(
        "title",
        /\/clients\/northwind-industries-holdings\/northwind-industries-holdings-customer-portal-monorepo$/,
      );
      await expect(northwind.locator(".project-item-line")).toHaveText(
        "main · агент не запущен",
      );
      // ADE-851: where a card may now take a second line, one with room for
      // its branch and state keeps one.
      if (width === 320 || width === 1440)
        expect(
          rows.find((row) => row.name.startsWith("northwind"))?.agentLines,
        ).toBe(1);

      // The counts read as words to a screen reader; the figures are hidden.
      const payments = list.locator(".project-item", {
        hasText: "payments-gateway",
      });
      await expect(payments.locator(".project-item-line")).toHaveText(
        "main · Claude Code лимит исчерпан",
      );
      await expect(payments.locator(".project-item-figures")).toHaveText(
        /^\s*30\s*·\s*5\s*$/,
      );
      await expect(payments).toHaveAccessibleDescription(
        "30 worktree · 5 терминалов работают",
      );
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, "worst-projects");
    });
  });
}

test.describe("Navigation at 1440px", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("no back and forward arrows; the rail holds the app's sections", async ({
    page,
  }, info) => {
    await page.goto("/");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    // ADE is an app, not a site: the rail and the project tabs navigate.
    await expect(
      page
        .getByRole("banner")
        .getByRole("button", { name: /^(Назад|Вперёд)$/ }),
    ).toHaveCount(0);

    const rail = page.getByRole("navigation", { name: "Разделы" });
    const names = [
      "Проекты",
      "Агенты",
      "Обзор",
      "Лимиты",
      "Ресурсы",
      "Локальные модели",
      "Настройки",
    ];
    await expect(rail.getByRole("link")).toHaveText(names);

    // Settings follows the last feature section in the same list.
    const box = async (name: string) => {
      const found = await rail
        .getByRole("link", { name, exact: true })
        .boundingBox();
      if (!found) throw new Error(`no box for ${name}`);
      return found;
    };
    const models = await box("Локальные модели");
    const settings = await box("Настройки");
    expect(settings.y - (models.y + models.height)).toBeLessThan(24);

    // Each page without data yet says what will be there, once. ADE-182:
    // «Агенты» lists the roles of every project instead.
    for (const name of ["Агенты", "Обзор"]) {
      await rail.getByRole("link", { name, exact: true }).click();
      const title = page.getByRole("heading", { level: 2, name });
      await expect(title).toBeFocused();
      const section = page.locator(".section-page");
      if (name === "Агенты") {
        await expect(section.locator(".global-roster-group")).not.toHaveCount(
          0,
        );
        await expect(section.locator(".section-empty")).toHaveCount(0);
        continue;
      }
      await expect(section.locator(".section-empty")).toHaveCount(1);
      await expect(section.locator(".section-empty")).toContainText(
        "Пока нет данных",
      );
    }
    await rail.getByRole("link", { name: "Настройки", exact: true }).click();
    await expect(
      page.getByRole("heading", { level: 2, name: "Настройки" }),
    ).toBeFocused();
    await expect(page.getByRole("combobox", { name: "Язык" })).toHaveText(
      "Русский",
    );
    await capture(page, info, "section-settings");
  });
});

test.describe("Frame keyboard at 390px", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });

  test("the menu opens the sections drawer and gives focus back", async ({
    page,
  }, info) => {
    await page.goto("/");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    // The phone browser is not a window: no window buttons (ADE-19).
    await expect(page.locator(".window-controls")).toHaveCount(0);
    await capture(page, info, "header");
    const menu = page.getByRole("button", { name: "Меню", exact: true });
    await page.keyboard.press("Tab");
    await page.keyboard.press("Tab");
    await expect(menu).toBeFocused();
    await page.keyboard.press("Enter");
    const drawer = page.getByRole("dialog", { name: "Меню" });
    await expect(drawer).toBeVisible();
    await expect(menu).toHaveAttribute("aria-expanded", "true");
    const focusInside = await page.evaluate(() =>
      Boolean(document.activeElement?.closest("dialog")),
    );
    expect(focusInside).toBe(true);
    await capture(page, info, "drawer");
    await page.keyboard.press("Escape");
    await expect(drawer).toBeHidden();
    await expect(menu).toBeFocused();
    await expect(menu).toHaveAttribute("aria-expanded", "false");

    await menu.click();
    await drawer.getByRole("link", { name: "Агенты" }).click();
    await expect(drawer).toBeHidden();
    await expect(
      page.getByRole("heading", { level: 2, name: "Агенты" }),
    ).toBeFocused();
    expect(await horizontalOverflow(page)).toEqual([]);
  });
});

test.describe("Project filter at 390px", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });

  test("Все, Активные and Архив filter the list", async ({ page }, info) => {
    await page.goto("/");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    const filter = page.getByRole("group", { name: "Фильтр проектов" });
    const list = page.getByRole("list", { name: "Список проектов" });
    const all = filter.getByRole("button", { name: /^Все/ });
    const active = filter.getByRole("button", { name: /^Активные/ });
    const archive = filter.getByRole("button", { name: /^Архив/ });
    await expect(all).toHaveAttribute("aria-pressed", "true");
    await expect(all).toHaveAccessibleName("Все 4");
    await expect(list.getByRole("listitem")).toHaveCount(4);

    await active.click();
    await expect(active).toHaveAttribute("aria-pressed", "true");
    await expect(all).toHaveAttribute("aria-pressed", "false");
    await expect(list.getByRole("listitem")).toHaveCount(2);
    await expect(list).toContainText("Лотос");
    await expect(list).not.toContainText("Синица");
    await capture(page, info, "filter-active");

    await archive.press("Enter");
    await expect(archive).toHaveAttribute("aria-pressed", "true");
    await expect(list).toHaveCount(0);
    await expect(page.getByText("Архив пуст")).toBeVisible();

    await all.click();
    await expect(list.getByRole("listitem")).toHaveCount(4);
  });
});

test.describe("Деплой row at 1440px", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("expands and collapses from the keyboard", async ({ page }) => {
    await openOverview(page, payments);
    const toggle = page.getByRole("button", {
      name: "Деплой (сервер)",
      exact: true,
    });
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    const panel = page.locator(
      `[id="${await toggle.getAttribute("aria-controls")}"]`,
    );
    await expect(panel).toBeHidden();

    await toggle.focus();
    await page.keyboard.press("Enter");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(panel).toBeVisible();
    await expect(panel).toContainText(
      "Версия и время последнего деплоя появятся",
    );
    await expect(toggle).toBeFocused();

    await page.keyboard.press("Space");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(panel).toBeHidden();
    await expect(toggle).toBeFocused();
  });
});

test.describe("Frame at 320px", () => {
  test.use({
    viewport: { width: 320, height: 568 },
    isMobile: true,
    hasTouch: true,
  });

  test("no view scrolls sideways", async ({ page }, info) => {
    for (const { url, ready } of [
      { url: "/", ready: "Лотос" },
      { url: "/?data=worst", ready: "payments-gateway" },
      { url: projectUrl(lotos), ready: "Ждёт вас" },
      { url: projectUrl(payments), ready: "Ждёт вас" },
      { url: projectUrl(longName), ready: "Ждёт вас" },
      { url: projectUrl(payments, "&tab=worktree"), ready: "Worktree" },
      { url: projectUrl(payments, "&tab=ci"), ready: "Прогоны основной ветки" },
      { url: projectUrl(payments, "&tab=code"), ready: "Код" },
      {
        url: projectUrl(payments, "&tab=settings"),
        ready: "Настройки проекта",
      },
      { url: "/?section=agents", ready: "Агенты" },
    ]) {
      await page.goto(url);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await expect(
        page.getByText(ready).filter({ visible: true }).first(),
      ).toBeVisible();
      await page.evaluate(async () => {
        await document.fonts.ready;
      });
      expect(await horizontalOverflow(page), url).toEqual([]);
    }
    await page.goto(projectUrl(payments));
    await expect(
      page.getByRole("heading", { level: 3, name: "Ждёт вас", exact: true }),
    ).toBeVisible();
    await capture(page, info, "worst-overview");
  });
});
