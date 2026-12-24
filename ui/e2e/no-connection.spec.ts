// ADE-549: without a connection to the core nobody can know which project is
// active, how many terminals run and what an agent does, so the page and the
// list say «Нет связи» instead. The core is the bridge of `control-core.ts`: no
// real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import type { Common_AccountLimitReading } from "../src/ipc/wire.generated";
import { breakable, line } from "./support/connection";
import { shot } from "./support/core-build";
import {
  addControlCore,
  mainAccount,
  singleId,
  teamId,
  terminals,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const labels = {
  ru: {
    active: "Активен",
    away: "Нет связи",
    filter: /^Активные/,
    all: /^Все/,
    folders: "нет worktree",
    running: "1 терминал работает",
    branch: "ветка main",
    line: "main · Нет связи",
    noPm: "ПМ не назначен",
    nothing: "Ничего не ждёт",
    unknown: "нет данных Нет связи с ядром adehq.",
    singleNothing: "Ждёт вас: ничего",
    singleUnknown: "Ждёт вас: нет данных",
    noAccount: "Аккаунт для запуска недоступен. Настройки аккаунтов",
    noRuns: "CI недоступен",
    noLoad: "Собираем показатели нагрузки.",
    machine: "Нагрузка ПК",
  },
  en: {
    active: "Active",
    away: "No connection",
    filter: /^Active/,
    all: /^All/,
    folders: "no worktrees",
    running: "1 terminal running",
    branch: "main",
    line: "main · No connection",
    noPm: "No PM assigned",
    nothing: "Nothing waiting",
    unknown: "no data No connection to the adehq core.",
    singleNothing: "Waiting for you: nothing",
    singleUnknown: "Waiting for you: no data",
    noAccount: "The start account is unavailable. Account settings",
    noRuns: "CI is unavailable",
    noLoad: "Collecting system load.",
    machine: "Computer load",
  },
} as const;

/** What the account of the running agent has left: 41% of a week is used. */
const reading: Common_AccountLimitReading = {
  source: "claude_statusline",
  read_at: new Date().toISOString(),
  verdict: "room",
  windows: [
    {
      name: "seven_day",
      used_percent: 41,
      resets_at: null,
      window_minutes: 10_080,
      reached: false,
    },
  ],
};

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test.describe(`no connection, ${language}-${String(width)}`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });
    const text = labels[language];
    const open = async (
      page: Page,
      path: string,
      more: Partial<ControlSetup> = {},
    ) => {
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
        ...more,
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

    test("the list says so in place of what runs, and the filter comes back", async ({
      page,
    }, info) => {
      await open(page, "/");
      const list = page.locator(".rail .project-list");
      const card = (id: string) =>
        page.locator(`.project-item[data-project-id="${id}"]`);
      const active = page.getByRole("button", { name: text.filter });
      const all = page.getByRole("button", { name: text.all });
      const counts = card(teamId).locator(".project-item-counts");
      const dot = card(teamId).locator(".project-dot");
      await active.click();
      await expect(active).toHaveAttribute("aria-pressed", "true");
      await expect(active.locator(".count")).toHaveText("1");
      await expect(list.getByRole("listitem")).toHaveCount(1);
      await expect(counts).toContainText(text.running);

      await line(page, false);
      for (const id of [teamId, singleId])
        await expect(card(id).locator(".project-item-line")).toHaveText(
          text.line,
        );
      await expect(dot).toHaveAttribute("data-tone", "idle");
      await expect(counts.locator(".visually-hidden")).toHaveText(text.folders);
      await expect(counts.locator(".project-item-figure")).toHaveCount(1);
      // Who is active is unknown: the choice waits, and every project is shown.
      await expect(active).toBeDisabled();
      await expect(active.locator(".count")).toHaveCount(0);
      await expect(all).toHaveAttribute("aria-pressed", "true");
      await expect(list.getByRole("listitem")).toHaveCount(2);
      await frame(
        page,
        info.outputPath(`ade-549-away-list-${language}-${String(width)}.png`),
      );

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(active).toBeEnabled();
      await expect(active).toHaveAttribute("aria-pressed", "true");
      await expect(active.locator(".count")).toHaveText("1");
      await expect(list.getByRole("listitem")).toHaveCount(1);
      await expect(counts).toContainText(text.running);
    });

    test("the project's page has one mark for it", async ({ page }, info) => {
      await open(page, `/?project=${teamId}`);
      const badge = page
        .locator(".project-head .state-badge")
        .filter({ visible: true });
      const kind = page.locator(".project-head-kind");
      await expect(badge).toHaveText(text.active);
      await expect(kind).toContainText(text.running);

      await line(page, false);
      await expect(badge).toHaveText(text.away);
      await expect(badge).toHaveAttribute("data-tone", "idle");
      await expect(kind).toContainText(text.folders);
      await expect(kind).toContainText(text.branch);
      await expect(kind).not.toContainText(text.running);
      await expect(kind).not.toHaveAttribute(
        "title",
        new RegExp(text.running, "u"),
      );
      await expect(kind.locator(".state-line")).not.toHaveAttribute(
        "data-active",
        "",
      );
      await frame(
        page,
        info.outputPath(`ade-549-away-page-${language}-${String(width)}.png`),
      );

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(badge).toHaveText(text.active);
      await expect(badge).toHaveAttribute("data-tone", "ok");
      await expect(kind).toContainText(text.running);
    });

    // What neither a width nor a language changes runs once.
    if (language === "ru" && width === 390)
      for (const [area, card, empty] of [
        ["the PM", ".ov-pm", text.noPm],
        ["what waits", ".ov-waiting", text.nothing],
      ] as const)
        test(`the card of ${area} does not say that there is nothing`, async ({
          page,
        }) => {
          await open(page, `/?project=${teamId}`);
          const said = page.locator(card).locator(".ov-empty");
          await expect(said).toContainText(empty);
          await line(page, false);
          await expect(said).toHaveText(text.unknown);
          // The window tries again by itself, at most ten seconds apart.
          await line(page, true);
          await expect(said).toContainText(empty);
        });

    test("the quiet line of a project with one agent says so too", async ({
      page,
    }, info) => {
      await open(page, `/?project=${singleId}`);
      const said = page.locator(".single-agent-waiting-none");
      await expect(said).toHaveText(text.singleNothing);
      await line(page, false);
      await expect(said).toHaveText(text.singleUnknown);
      await said.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      await frame(
        page,
        info.outputPath(`ade-549-away-single-${language}-${String(width)}.png`),
      );
      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(said).toHaveText(text.singleNothing);
    });

    // ADE-648: the cards blamed the account, GitHub and the computer.
    for (const [agent, name, known, setup] of [
      ["not started", "idle", text.noAccount, {}],
      [
        "at work",
        "running",
        "41",
        { terminals, limits: { [mainAccount]: reading } },
      ],
    ] as const)
      test(`the cards of one agent, ${agent}, name the connection as the cause`, async ({
        page,
      }, info) => {
        await open(page, `/?project=${singleId}`, setup);
        const limits = page.locator('[data-block="agent-limits"]');
        const load = page.locator(".ov-load");
        // What stands in «CI», «Лимиты агента» and «Нагрузка», in this order.
        const said = page.locator(
          [
            ".ov-ci .ov-empty",
            '[data-block="agent-limits"] :is(.ov-empty, .no-account, .ov-agent-window)',
            ".ov-load .ov-row-panel .ov-empty",
          ].join(", "),
        );
        const live = [text.noRuns, known, text.noLoad];
        await load.locator(".ov-disclosure-hit").click();
        await expect(said).toContainText(live);

        await line(page, false);
        await expect.soft(said).toHaveText(live.map(() => text.unknown));
        await expect.soft(limits.getByRole("link")).toHaveCount(0);
        for (const [card, part] of [
          ["limits", limits],
          ["load", load],
        ] as const) {
          await part.evaluate((element) =>
            element.scrollIntoView({ block: "center" }),
          );
          await frame(
            page,
            info.outputPath(
              `ade-648-away-${name}-${card}-${language}-${String(width)}.png`,
            ),
          );
        }
        await load.getByRole("button", { name: text.machine }).click();
        const machine = page.locator(".ov-machine-dialog[open]");
        await expect
          .soft(machine.locator(".ov-empty"))
          .toHaveText(text.unknown);
        await page.keyboard.press("Escape");
        await expect(machine).toHaveCount(0);

        // The window tries again by itself, at most ten seconds apart.
        await line(page, true);
        await expect(said).toContainText(live, { timeout: 15_000 });
      });
  });
