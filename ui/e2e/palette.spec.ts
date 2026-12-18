// ADE-281: the command palette on demo data. Its keys, a disabled row with
// its reason, a project's actions, the phone's sheet, and its four states at
// four widths in both languages for the PM's read.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import { addControlCore, teamId, workerTerminal } from "./support/control-core";

const words = {
  ru: {
    locale: "ru-RU",
    palette: "Палитра команд",
    field: "Поиск и команды",
    projects: "Проекты",
    recent: "Недавние",
    clear: "Очистить недавние",
    noRecent: "Недавних пока нет.",
    tasks: "Задачи",
    back: "Назад",
    settings: "Настройки",
    app: "Приложение",
    navigation: "Навигация",
    sections: "Разделы",
  },
  en: {
    locale: "en-US",
    palette: "Command palette",
    field: "Search and commands",
    projects: "Projects",
    recent: "Recent",
    clear: "Clear recent",
    noRecent: "Nothing recent yet.",
    tasks: "Tasks",
    back: "Back",
    settings: "Settings",
    app: "App",
    navigation: "Navigation",
    sections: "Sections",
  },
};

const project = "Лотос";

async function ready(page: Page, path = "/") {
  await page.goto(path);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

/** No word of a row is split over two lines inside its letters. */
async function wholeWords(page: Page) {
  const split = await page.evaluate(() =>
    [
      ...document.querySelectorAll<HTMLElement>(
        ".command-palette[open] :is(.palette-label, .palette-chip, .palette-detail, .palette-reason, .palette-group-title)",
      ),
    ].flatMap((element) => {
      const text = element.textContent ?? "";
      const range = document.createRange();
      const broken: string[] = [];
      for (const match of text.matchAll(/\S+/g)) {
        const node = [...element.childNodes].find(
          (child) => child.nodeType === Node.TEXT_NODE,
        );
        if (!node || element.childNodes.length !== 1) continue;
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        if (range.getClientRects().length > 1) broken.push(match[0]);
      }
      return broken;
    }),
  );
  expect(split, "words broken across lines").toEqual([]);
}

test.describe("the palette's keys", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("Ctrl+K, the top bar field and Ctrl+, open what they say", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    const palette = page.getByRole("dialog", { name: text.palette });
    const field = palette.getByRole("combobox", { name: text.field });

    await page.keyboard.press("Control+K");
    await expect(field).toBeFocused();
    // The same chord closes it again.
    await page.keyboard.press("Control+K");
    await expect(palette).toBeHidden();

    const opener = page.getByRole("button", { name: text.field });
    await expect(opener).toHaveAttribute("aria-keyshortcuts", "Control+K");
    await opener.click();
    await expect(field).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(palette).toBeHidden();
    await expect(opener).toBeFocused();

    await page.keyboard.press("Control+,");
    await expect(page).toHaveURL(/[?&]section=settings(?:&|$)/);
    await expect(
      page.getByRole("heading", { level: 2, name: text.settings, exact: true }),
    ).toBeFocused();
  });
});

test.describe("the palette's rows", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("a disabled row stays in the list and says why", async ({ page }) => {
    const text = words.ru;
    await ready(page);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: text.palette });
    await palette.getByRole("combobox").fill("очистить");
    const row = palette.getByRole("option", { name: text.clear });
    await expect(row).toHaveAttribute("aria-disabled", "true");
    await expect(row).toHaveAttribute("aria-selected", "true");
    await expect(row).toContainText(text.noRecent);
    // Said once, in its row, as a note: an empty list is normal (ADE-281).
    // The field still reads it.
    await expect(palette.locator(".palette-foot")).not.toContainText(
      text.noRecent,
    );
    await expect(palette.getByRole("combobox")).toHaveAccessibleDescription(
      text.noRecent,
    );
    const colour = (selector: string) =>
      row
        .locator(selector)
        .evaluate((element) => getComputedStyle(element).color);
    expect(await colour(".palette-reason")).toBe(
      await colour(".palette-label"),
    );
    // Enter on it runs nothing and reads the reason out.
    await page.keyboard.press("Enter");
    await expect(palette).toBeVisible();
    await expect(
      palette.locator('[role="status"][aria-live="polite"]'),
    ).toHaveText(text.noRecent);
  });

  test("a project's actions open with → and go back with ←", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: text.palette });
    const field = palette.getByRole("combobox");
    await field.fill("лот");
    const found = palette.getByRole("group", {
      name: text.projects,
      exact: true,
    });
    await expect(found.getByRole("option", { name: project })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await page.keyboard.press("ArrowRight");
    await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
    await expect(field).toHaveValue("");
    await expect(
      palette.getByRole("option", { name: text.tasks, exact: true }),
    ).toBeVisible();
    await page.keyboard.press("ArrowLeft");
    await expect(palette.locator(".palette-crumb")).toHaveCount(0);

    await field.fill("лот");
    await page.keyboard.press("Tab");
    await field.fill(text.tasks);
    await page.keyboard.press("Enter");
    await expect(palette).toBeHidden();
    await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);
    await expect(page).toHaveURL(/[?&]tab=tasks(?:&|$)/);

    // What was chosen comes back first under «Недавние».
    await page.keyboard.press("Control+K");
    await expect(
      palette
        .getByRole("group", { name: text.recent, exact: true })
        .getByRole("option")
        .first(),
    ).toHaveAccessibleName(text.tasks);
  });
});

test.describe("the palette on a phone", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    reducedMotion: "reduce",
  });

  test("is a sheet from the bottom with the field at its top", async ({
    page,
  }) => {
    const text = words.ru;
    await ready(page);
    await page.getByRole("button", { name: text.palette }).click();
    const palette = page.getByRole("dialog", { name: text.palette });
    await expect(palette.getByRole("combobox")).toBeFocused();
    const box = await palette.boundingBox();
    expect(box).not.toBeNull();
    if (!box) return;
    expect(Math.round(box.x)).toBe(0);
    expect(Math.round(box.width)).toBe(390);
    expect(Math.round(box.y + box.height)).toBe(844);
    await palette.getByRole("combobox").fill("лот");
    const row = palette.getByRole("option", { name: project });
    const height = (await row.boundingBox())?.height ?? 0;
    expect(height).toBeGreaterThanOrEqual(44);
    // No → key on a phone: the «⋯» beside the row opens its actions.
    await palette
      .getByRole("button", { name: new RegExp(project) })
      .first()
      .click();
    await expect(palette.locator(".palette-crumb")).toHaveText(`${project} ›`);
    await palette.getByRole("button", { name: text.back }).click();
    await expect(palette.locator(".palette-crumb")).toHaveCount(0);
  });
});

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test.describe(`palette states in ${language} at ${width}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });

      test("empty, typed, disabled and a project's actions", async ({
        page,
      }, info) => {
        await ready(page);
        const palette = page.getByRole("dialog", { name: text.palette });
        const field = palette.getByRole("combobox");
        const open = async () => {
          await page.getByRole("button", { name: text.palette }).click();
          await expect(field).toBeFocused();
        };
        const capture = async (state: string) => {
          await page.evaluate(() => document.fonts.ready);
          await noSideScroll(page, width);
          await wholeWords(page);
          await shot(page, {
            path: info.outputPath(`palette-${state}-${language}-${width}.png`),
            animations: "disabled",
          });
        };

        // The rail's «Настройки» icon, read while nothing covers the rail;
        // the rail shows from 1200 px (75rem).
        const railIcon =
          width >= 1200
            ? await page
                .getByRole("navigation", { name: text.sections, exact: true })
                .getByRole("link", { name: text.settings, exact: true })
                .locator("svg")
                .first()
                .evaluate((icon) => icon.innerHTML)
            : undefined;

        // Before anything is opened «Очистить недавние» has nothing to clear.
        await open();
        await field.fill(language === "ru" ? "очистить" : "clear");
        await expect(
          palette.getByRole("option", { name: text.clear }),
        ).toHaveAttribute("aria-disabled", "true");
        await capture("disabled");
        await page.keyboard.press("Escape");

        // A project opened from the palette fills «Недавние».
        await open();
        await field.fill("лот");
        await page.keyboard.press("Enter");
        await expect(page).toHaveURL(/[?&]project=demo-lotos(?:&|$)/);

        await open();
        await expect(
          palette.getByRole("group", { name: text.recent, exact: true }),
        ).toBeVisible();
        await capture("empty");

        // ADE-281, the PM's points. 2: the project's row names it once.
        const recentRow = palette
          .getByRole("group", { name: text.recent, exact: true })
          .getByRole("option")
          .first();
        await expect(recentRow).toHaveAccessibleName(project);
        await expect(recentRow.locator(".palette-chip")).toHaveCount(0);
        // Point 4: the app's «Настройки» has the rail's icon.
        const appSettings = palette
          .getByRole("group", { name: text.app, exact: true })
          .getByRole("option", { name: text.settings, exact: true });
        if (railIcon !== undefined) {
          expect(
            await appSettings
              .locator(".palette-mark svg")
              .evaluate((icon) => icon.innerHTML),
          ).toBe(railIcon);
        }
        // Point 6: no key chips on touch; the keyboard's widths keep them.
        if (width === 390) {
          await expect(palette.locator("kbd:visible")).toHaveCount(0);
        } else {
          await expect(palette.locator("kbd:visible").first()).toBeVisible();
        }
        // The nit, at every width: the highlighted row's «⋯» is inside its
        // highlight.
        await expect(recentRow).toHaveAttribute("aria-selected", "true");
        // Review B23: the row is the option's own wrapper.
        const line = recentRow.locator("xpath=..");
        const [box, more] = await Promise.all([
          line.boundingBox(),
          line.locator(".palette-more").boundingBox(),
        ]);
        if (!box || !more) throw new Error("No Recent row or its «⋯»");
        expect(more.x).toBeGreaterThanOrEqual(box.x);
        expect(more.x + more.width).toBeLessThanOrEqual(box.x + box.width);
        expect(
          await line.evaluate(
            (element) => getComputedStyle(element).backgroundColor,
          ),
        ).not.toBe("rgba(0, 0, 0, 0)");

        await field.fill(language === "ru" ? "на" : "se");
        await expect(palette.getByRole("option").first()).toBeVisible();
        await capture("typed");
        await page.keyboard.press("Escape");

        await open();
        await field.fill("лот");
        await field.press("ArrowRight");
        await expect(palette.locator(".palette-crumb")).toHaveText(
          `${project} ›`,
        );
        await capture("actions");
        // Point 4: each tab's row has that tab's icon, not one for all.
        const marks = await palette
          .getByRole("group", { name: text.navigation, exact: true })
          .locator(".palette-mark")
          .evaluateAll((icons) => icons.map((icon) => icon.innerHTML));
        expect(marks.length).toBeGreaterThan(1);
        expect(new Set(marks).size).toBe(marks.length);
      });
    });
  }
}

// Review B16 and B17: a role's form chosen in the palette opens where its
// «⋯» opens it and keeps the keyboard; the chosen tab does not take it back.
test.describe("a role's forms from the palette", () => {
  test.use({ locale: "ru-RU", viewport: { width: 1440, height: 900 } });

  test("«Изменить права роли» and «Восстановление» keep the focus in their forms", async ({
    page,
  }) => {
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await expect(header).toBeVisible();
    const palette = page.getByRole("dialog", { name: words.ru.palette });
    const choose = async (label: string) => {
      await page.keyboard.press("Control+K");
      await palette.getByRole("combobox").fill(label);
      await palette
        .getByRole("option", { name: label, exact: true })
        .filter({ hasText: "Разработчик 2" })
        .first()
        .click();
      await expect(palette).toBeHidden();
    };
    /** Enough frames for any focus the palette queued to land. */
    const frames = () =>
      page.evaluate(
        () =>
          new Promise<void>((done) => {
            let left = 6;
            const tick = () =>
              --left > 0 ? requestAnimationFrame(tick) : done();
            requestAnimationFrame(tick);
          }),
      );

    await choose("Изменить права роли");
    const sets = header.getByRole("form", { name: "Изменить права роли" });
    await expect(sets).toBeVisible();
    await expect(sets.locator("input:checked")).toBeFocused();
    await frames();
    await expect(sets).toBeVisible();
    await expect(sets.locator("input:checked")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(sets).toHaveCount(0);

    await choose("Восстановление");
    const recovery = header.getByRole("form", {
      name: "Восстановление без вас",
    });
    await expect(recovery).toBeVisible();
    const first = recovery.getByRole("switch").first();
    await expect(first).toBeFocused();
    await frames();
    await expect(recovery).toBeVisible();
    await expect(first).toBeFocused();
  });
});
