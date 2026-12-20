import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

const labels = {
  ru: {
    locale: "ru-RU",
    overview: "Обзор",
    duration: "за 3 мин 12 с",
    settings: "Настройки",
    palette: "Палитра команд",
    commands: "Команды",
    language: "Язык",
    menu: "Меню",
    projects: "Проекты",
    general: "Общие",
  },
  en: {
    locale: "en-US",
    overview: "Overview",
    duration: "in 3 min 12 sec",
    settings: "Settings",
    palette: "Command palette",
    commands: "Commands",
    language: "Language",
    menu: "Menu",
    projects: "Projects",
    general: "General",
  },
};
const names = { ru: "Русский", en: "English" };

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1440]) {
    test.describe(`${language} at ${width}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 900 },
      });

      test("captures the localized overview, command palette and app settings", async ({
        page,
      }, info) => {
        await page.goto("/?project=demo-lotos");
        await expect(page.locator("html")).toHaveAttribute("lang", language);
        const tabs = page.getByRole("tablist");
        await expect(
          tabs.getByRole("tab", { name: text.overview, exact: true }),
        ).toHaveAttribute("aria-selected", "true");
        await expect(page.locator(".ov-ci-summary")).toHaveText(text.duration);
        await page.evaluate(() => document.fonts.ready);
        const capture = (view: string) =>
          shot(page, {
            path: info.outputPath(
              `${info.project.name}-${width}-${language}-${view}.png`,
            ),
            animations: "disabled",
            fullPage: true,
          });
        await capture("overview");

        await page
          .getByRole("button", { name: text.palette, exact: true })
          .click();
        const palette = page.getByRole("dialog", { name: text.palette });
        // ADE-281: the empty palette shows recent items and «Здесь»; the
        // «Команды» chip lists the sections.
        await palette
          .getByRole("button", { name: text.commands, exact: true })
          .click();
        await expect(
          palette.getByRole("option", { name: text.projects, exact: true }),
        ).toBeVisible();
        await capture("commands");
        await page.keyboard.press("Escape");
        await expect(palette).toBeHidden();

        if (width === 390)
          await page
            .getByRole("button", { name: text.menu, exact: true })
            .click();
        await page
          .getByRole("link", { name: text.settings, exact: true })
          .click();
        // ADE-73: Settings in sections; a phone lists them first.
        if (width === 390)
          await page
            .getByRole("link", { name: new RegExp(`^${text.general}`) })
            .click();
        const select = page.getByRole("combobox", { name: text.language });
        await expect(select).toHaveText(names[language]);
        await capture("settings");

        // ADE-73 review B1: a letter typed on the closed list opens it on the
        // match and chooses nothing, and Escape keeps the value. Playwright
        // presses Latin letters only, so the Russian run, with «English» to
        // find, covers it.
        if (language === "ru") {
          await select.focus();
          await page.keyboard.press("e");
          await expect(select).toHaveAttribute("aria-expanded", "true");
          const match = page.getByRole("option", {
            name: names.en,
            exact: true,
          });
          await expect(select).toHaveAttribute(
            "aria-activedescendant",
            (await match.getAttribute("id")) ?? "no option id",
          );
          await expect(select).toHaveText(names.ru);
          await expect(page.locator("html")).toHaveAttribute("lang", "ru");
          await page.keyboard.press("Escape");
          await expect(select).toHaveAttribute("aria-expanded", "false");
          await expect(select).toBeFocused();
          await expect(select).toHaveText(names.ru);
          await expect(page.locator("html")).toHaveAttribute("lang", "ru");
          expect(
            await page.evaluate(() =>
              localStorage.getItem("ade.ui.language.v1"),
            ),
          ).not.toBe("en");
        }

        const other = language === "ru" ? "en" : "ru";
        await select.click();
        // ADE-73 review N1: the open list, a sheet on a phone.
        const picker = page.getByRole("listbox", { name: text.language });
        await expect(picker).toBeVisible();
        await expect(picker.getByRole("option")).toHaveText([
          names.en,
          names.ru,
        ]);
        await capture("settings-open");
        await page.getByRole("option", { name: names[other] }).click();
        await expect(page.locator("html")).toHaveAttribute("lang", other);
        await expect(page).toHaveTitle(`${labels[other].settings} | adehq`);
        await expect(
          page.getByRole("combobox", { name: labels[other].language }),
        ).toHaveText(names[other]);
        await page.reload();
        await expect(page.locator("html")).toHaveAttribute("lang", other);
        await expect(
          page.getByRole("combobox", { name: labels[other].language }),
        ).toHaveText(names[other]);
      });
    });
  }
}

for (const width of [1024, 1200]) {
  test(`ADE-218 language picker at ${width}px`, async ({
    page,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "one browser captures the picker");
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?section=settings&settings=general");
    const select = page.getByRole("combobox", { name: /^(Language|Язык)$/ });
    const capture = (view: string) =>
      shot(page, {
        path: info.outputPath(`ade-218-settings-${view}-${width}.png`),
        animations: "disabled",
      });
    if (width === 1024) {
      await page.locator(".topbar-menu").click();
      const drawer = page.locator("dialog.drawer[open]");
      await expect(drawer).toBeVisible();
      await capture("drawer");
      await page.keyboard.press("Escape");
      await expect(drawer).toBeHidden();
    } else {
      await expect(page.locator(".workspace > .sections")).toBeVisible();
    }
    await select.click();
    const picker = page.getByRole("listbox", { name: /^(Language|Язык)$/ });
    await expect(picker.getByRole("option")).toHaveText([names.en, names.ru]);
    await page.evaluate(() => document.fonts.ready);
    await capture("language-picker");
  });
}

test.describe("command navigation and saved registries", () => {
  test.use({ locale: "th-TH", viewport: { width: 1440, height: 900 } });

  test("Ctrl+K runs a filtered existing action with the keyboard", async ({
    page,
  }) => {
    await page.goto("/");
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await page.keyboard.press("Control+K");
    const input = page.getByRole("combobox", { name: "Search and commands" });
    await expect(input).toBeFocused({ timeout: 2000 });
    await input.fill("tings");
    // The section comes first; its pages follow under «Settings».
    await expect(
      page.getByRole("option", { selected: true }),
    ).toHaveAccessibleName("Settings");
    await input.press("Enter");
    await expect(
      page.getByRole("dialog", { name: "Command palette" }),
    ).toBeHidden();
    await expect(page).toHaveURL(/[?&]section=settings(?:&|$)/);
    await expect(
      page.getByRole("heading", { name: "Settings", exact: true }),
    ).toBeFocused();
  });

  test("a layout saved before ADE-73 keeps its order and hidden sections", async ({
    page,
  }) => {
    // ADE-73 review B2: the rail's ids then were waiting, limits, spend,
    // models, teams and settings. «Ждёт вас» hidden becomes Overview hidden;
    // Resources took both Usage and Models, so it stays while one was shown.
    await page.addInitScript(() => {
      localStorage.setItem(
        "ade.ui.rail.v1",
        JSON.stringify({
          order: ["settings", "teams", "projects"],
          hidden: ["waiting", "models"],
        }),
      );
      localStorage.setItem(
        "ade.ui.commands.v1",
        JSON.stringify({
          order: ["section:teams", "searchProjects"],
          hidden: ["newProject", "section:spend", "section:models"],
        }),
      );
    });

    await page.goto("/?project=demo-lotos&tab=ci");
    await expect(
      page.getByRole("navigation", { name: "Sections" }).getByRole("link"),
    ).toHaveText([
      "Settings",
      "Agents",
      "Limits",
      "Resources",
      "Local models",
      "Projects",
    ]);

    // ADE-281 retired the palette layout key of before: the palette ignores
    // it, so the sections follow the saved rail, Resources included, and
    // «New project» stays.
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette
      .getByRole("button", { name: "Commands", exact: true })
      .click();
    await expect(
      palette
        .getByRole("group", { name: "Sections", exact: true })
        .getByRole("option"),
    ).toHaveText([
      "Settings",
      "Agents",
      "Limits",
      "Resources",
      "Local models",
      "Projects",
    ]);
    await expect(
      palette.getByRole("option", { name: "New project", exact: true }),
    ).toHaveCount(1);
  });

  test("the UI applies saved registry order and ignores missing entries", async ({
    page,
  }) => {
    await page.addInitScript(() => {
      localStorage.setItem(
        "ade.ui.rail.v1",
        JSON.stringify({
          order: ["unknown", "settings", "projects"],
          hidden: ["resources"],
        }),
      );
      localStorage.setItem(
        "ade.ui.project-tabs.v1",
        JSON.stringify({
          order: ["unknown", "tasks", "overview"],
          hidden: ["ci"],
        }),
      );
      localStorage.setItem(
        "ade.ui.commands.v1",
        JSON.stringify({
          order: ["unknown", "section:settings", "searchProjects"],
          hidden: ["newProject"],
        }),
      );
    });

    await page.goto("/?project=demo-lotos&tab=ci");
    await expect(
      page.getByRole("navigation", { name: "Sections" }).getByRole("link"),
    ).toHaveText([
      "Settings",
      "Projects",
      "Agents",
      "Overview",
      "Limits",
      "Local models",
    ]);
    const tabs = page.getByRole("tablist").getByRole("tab");
    await expect(tabs).toHaveText([
      "Tasks",
      "Agents",
      "Code",
      "Worktree",
      "Settings",
      "Overview",
    ]);
    await expect(
      page.getByRole("tab", { name: "Overview", exact: true }),
    ).toHaveAttribute("aria-selected", "true");

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette
      .getByRole("button", { name: "Commands", exact: true })
      .click();
    await expect(
      palette
        .getByRole("group", { name: "Sections", exact: true })
        .getByRole("option"),
    ).toHaveText([
      "Settings",
      "Projects",
      "Agents",
      "Overview",
      "Limits",
      "Local models",
    ]);
    await page.keyboard.press("Escape");
    await page.getByRole("link", { name: "Local models", exact: true }).click();
    await expect(page).toHaveURL(/[?&]section=local-models(?:&|$)/);
    await expect(
      page.getByRole("heading", { level: 2, name: "Local models" }),
    ).toBeFocused();
  });
});
