// ADE-549: the plan starts nobody in a project that the policy pauses, so its
// page and its card have one amber mark for it in place of the active and the
// idle one, and what runs stays beside it. The core is the bridge of
// `control-core.ts`: no real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import { breakable, line } from "./support/connection";
import { shot } from "./support/core-build";
import {
  addControlCore,
  publishProject,
  singleId,
  singleProject,
  teamId,
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";

const labels = {
  ru: {
    paused: "На паузе",
    active: "Активен",
    idle: "Не запущен",
    away: "Нет связи",
    missing: "Папка не найдена",
    running: "1 терминал работает",
    filter: /^Активные/,
  },
  en: {
    paused: "Paused",
    active: "Active",
    away: "No connection",
    missing: "Folder not found",
    running: "1 terminal running",
    filter: /^Active/,
  },
} as const;

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test.describe(`a paused project, ${language}-${String(width)}`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });
    const text = labels[language];
    const open = async (page: Page, path: string) => {
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        // Only the team's project has a live terminal.
        terminals: terminals.filter(({ id }) => id === workerTerminal),
      });
      await page.addInitScript(breakable);
      await page.goto(path);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
    };
    const frame = async (page: Page, path: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, { path, animations: "disabled" });
    };

    test("its page has one mark for it, and what runs stays beside", async ({
      page,
    }, info) => {
      await open(page, `/?project=${teamId}`);
      const badge = page
        .locator(".project-head .state-badge")
        .filter({ visible: true });
      const kind = page.locator(".project-head-kind");
      await expect(badge).toHaveText(text.active);

      await publishProject(page, { ...teamProject, paused: true });
      await expect(badge).toHaveText(text.paused);
      await expect(badge).toHaveAttribute("data-tone", "warn");
      await expect(kind).toContainText(text.running);
      await frame(
        page,
        info.outputPath(`ade-549-paused-page-${language}-${String(width)}.png`),
      );

      // What keeps the project from working at all comes first.
      await publishProject(page, {
        ...teamProject,
        paused: true,
        state: "missing",
      });
      await expect(badge).toHaveText(text.missing);
      await publishProject(page, { ...teamProject, paused: true });
      await expect(badge).toHaveText(text.paused);
      await line(page, false);
      await expect(badge).toHaveText(text.away);
      await expect(badge).toHaveAttribute("data-tone", "idle");

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(badge).toHaveText(text.paused);
      await publishProject(page, teamProject);
      await expect(badge).toHaveText(text.active);
      await expect(badge).toHaveAttribute("data-tone", "ok");
    });

    // What neither a width nor a language changes runs once.
    if (language === "ru" && width === 390)
      test(
        "a project where nothing runs says it in place of the idle mark",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          await open(page, `/?project=${singleId}`);
          const badge = page
            .locator(".project-head .state-badge")
            .filter({ visible: true });
          await expect(badge).toHaveText(labels.ru.idle);
          await publishProject(page, { ...singleProject, paused: true });
          await expect(badge).toHaveText(text.paused);
          await expect(badge).toHaveAttribute("data-tone", "warn");
        },
      );

    test("its card in the list says it beside the figures", async ({
      page,
    }, info) => {
      await open(page, "/");
      const card = (id: string) =>
        page.locator(`.project-item[data-project-id="${id}"]`);
      const mark = (id: string) => card(id).locator(".project-item-paused");
      const dot = (id: string) => card(id).locator(".project-dot");
      const active = page.getByRole("button", { name: text.filter });
      await expect(dot(teamId)).toHaveAttribute("data-tone", "active");
      await expect(dot(singleId)).toHaveAttribute("data-tone", "idle");
      await expect(mark(teamId)).toHaveCount(0);

      await publishProject(page, { ...teamProject, paused: true });
      await publishProject(page, { ...singleProject, paused: true });
      for (const id of [teamId, singleId]) {
        await expect(mark(id)).toHaveText(text.paused);
        await expect(mark(id)).toBeVisible();
        await expect(dot(id)).toHaveAttribute("data-tone", "warn");
        await expect(card(id)).toHaveAccessibleDescription(
          new RegExp(text.paused, "u"),
        );
      }
      // What runs is still counted.
      const counts = card(teamId).locator(".project-item-counts");
      await expect(counts).toContainText(text.running);
      await expect(active.locator(".count")).toHaveText("1");
      const inside = await counts.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      );
      expect(inside).toBe(true);
      await frame(
        page,
        info.outputPath(`ade-549-paused-list-${language}-${String(width)}.png`),
      );

      // A pause that nobody can check now is not shown.
      await line(page, false);
      await expect(mark(teamId)).toHaveCount(0);
      await expect(dot(teamId)).toHaveAttribute("data-tone", "idle");
      await line(page, true);
      await expect(mark(teamId)).toBeVisible();
      await publishProject(page, teamProject);
      await expect(mark(teamId)).toHaveCount(0);
      await expect(dot(teamId)).toHaveAttribute("data-tone", "active");
    });
  });
