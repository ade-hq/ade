// ADE-549: without a connection to the core nobody can know which project is
// active, how many terminals run and what an agent does, so the page and the
// list say «Нет связи» instead. The core is the bridge of `control-core.ts`: no
// real core, client or account.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_AccountLimitReading,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import { breakable, line } from "./support/connection";
import { addLateAnswers, publishEvent } from "./support/late-answer";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  mainAccount,
  nightAccount,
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
    noPm: "В команде нет ПМ",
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
    noPm: "The team has no PM",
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

type Again = {
  /** The window closes its connection, within two seconds. */
  close: () => void;
  /** Its next connection may open. */
  open: () => void;
  /** When it closed the last one, by the page's clock. */
  closed: number;
  /** The past sessions that the core finds; without them it names none. */
  sessions?: Terminals_PastSession[];
};

/**
 * ADE-651: a page that closes its own connection and opens another has no
 * cause to name meanwhile. A phone's page does so when it comes back from the
 * background. Here the window does it by itself: until `close()` the core says
 * that another program holds its store, and once the store is free the window
 * connects anew (`followHeldStore` in `core-source.ts`). Goes after the fake
 * core's own bridge.
 */
function connectsAnew() {
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  let held = true;
  let opens = 0;
  let open = () => {};
  const opened = new Promise<void>((resolve) => {
    open = resolve;
  });
  bridge.transformCallback = (callback) =>
    transformCallback((raw) => {
      const message = (raw as { message?: unknown } | null)?.message;
      if (held && message instanceof Uint8Array && message[0] === 0) {
        const frame = JSON.parse(
          new TextDecoder().decode(message.subarray(1)),
        ) as { result?: { store?: { state: string } } };
        if (frame.result?.store) {
          frame.result.store.state = "locked";
          const body = new TextEncoder().encode(JSON.stringify(frame));
          callback({
            ...(raw as object),
            message: new Uint8Array([0, ...body]),
          });
          return;
        }
      }
      if (again.sessions && message instanceof Uint8Array && message[0] === 0) {
        const frame = JSON.parse(
          new TextDecoder().decode(message.subarray(1)),
        ) as {
          result?: { terminals?: unknown[]; past_sessions?: unknown };
        };
        const { result } = frame;
        if (result?.terminals) {
          result.past_sessions = {
            plan_account_id: null,
            sessions: again.sessions,
          };
          const body = new TextEncoder().encode(JSON.stringify(frame));
          callback({
            ...(raw as object),
            message: new Uint8Array([0, ...body]),
          });
          return;
        }
      }
      callback(raw);
    });
  bridge.invoke = async (command, args) => {
    if (command === "core_close") again.closed = Date.now();
    if (command === "core_open" && opens++ > 0) await opened;
    return invoke(command, args);
  };
  const again: Again = {
    closed: 0,
    close: () => {
      held = false;
    },
    open: () => open(),
  };
  Object.assign(window, { ADE_AGAIN: again });
}

const again = (page: Page, step: "close" | "open") =>
  page.evaluate(
    (name) => (window as unknown as { ADE_AGAIN: Again }).ADE_AGAIN[name](),
    step,
  );

/** Notes whether the page has said `words` at any moment since it loaded. */
function listenFor(words: string) {
  const heard = { said: false };
  Object.assign(window, { ADE_HEARD: heard });
  new MutationObserver(() => {
    heard.said ||= Boolean(document.body?.textContent?.includes(words));
  }).observe(document, {
    childList: true,
    subtree: true,
    characterData: true,
  });
}

const heard = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_HEARD: { said: boolean } }).ADE_HEARD.said,
  );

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
      bridge?: () => void,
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
      if (bridge) await page.addInitScript(bridge);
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
        test(
          `the card of ${area} does not say that there is nothing`,
          { tag: "@nightly-webkit" },
          async ({ page }) => {
            await open(page, `/?project=${teamId}`);
            const said = page.locator(card).locator(".ov-empty");
            await expect(said).toContainText(empty);
            await line(page, false);
            await expect(said).toHaveText(text.unknown);
            // The window tries again by itself, at most ten seconds apart.
            await line(page, true);
            await expect(said).toContainText(empty);
          },
        );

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
        "59",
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

    test("the card of one agent says that nobody knows the agent", async ({
      page,
    }, info) => {
      await open(page, `/?project=${singleId}`);
      const card = page.locator(".single-agent-card");
      const agent = card.locator(".single-agent-row");
      const said = card.locator(".ov-empty");
      await expect(agent).toBeVisible();
      await expect(said).toHaveCount(0);

      await line(page, false);
      await expect(agent).toHaveCount(0);
      // What stands above the line over the project's mode.
      await expect
        .soft(card.locator(":scope > :first-child"))
        .toHaveText(text.unknown);
      await card.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      await frame(
        page,
        info.outputPath(`ade-651-away-agent-${language}-${String(width)}.png`),
      );

      // The window tries again by itself, at most ten seconds apart.
      await line(page, true);
      await expect(agent).toBeVisible({ timeout: 15_000 });
      await expect(said).toHaveCount(0);
    });

    test("a page that connects anew does not blame the account", async ({
      page,
    }, info) => {
      await page.clock.install();
      await page.addInitScript(listenFor, text.away);
      await open(page, `/?project=${singleId}`, {}, connectsAnew);
      const badge = page
        .locator(".project-head .state-badge")
        .filter({ visible: true });
      const card = page.locator(".single-agent-card");
      const limits = page.locator('[data-block="agent-limits"]');
      // What stands in the agent's card and in «Лимиты агента», in this order.
      const said = page.locator(
        [
          ".single-agent-card > :is(.single-agent-idle, .ov-empty)",
          ".single-agent-waiting-none",
          '[data-block="agent-limits"] :is(.ov-empty, .no-account)',
        ].join(", "),
      );
      const agent = card.locator(".single-agent-row");
      await expect(agent).toBeVisible();
      await expect(said).toContainText([
        "",
        text.singleNothing,
        text.noAccount,
      ]);
      await expect(badge).not.toHaveText(text.away);
      // The first connection has nothing old to show, and nothing says so.
      expect(await heard(page)).toBe(false);

      await again(page, "close");
      await expect(page.locator('[data-core="connecting"]')).toBeVisible({
        timeout: 10_000,
      });
      // ADE-658: until then what was read last stands.
      await page.clock.fastForward(4_000);
      await expect
        .soft(said)
        .toHaveText([text.unknown, text.singleUnknown, text.unknown]);
      await expect.soft(limits.getByRole("link")).toHaveCount(0);
      await expect.soft(badge).toHaveText(text.away);
      await card.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      await frame(
        page,
        info.outputPath(`ade-651-anew-${language}-${String(width)}.png`),
      );

      await again(page, "open");
      await expect(agent).toBeVisible();
      await expect(said).toContainText([
        "",
        text.singleNothing,
        text.noAccount,
      ]);
      await expect(badge).not.toHaveText(text.away);
    });

    // The bound is the same at every width and in every language and engine.
    if (language === "ru" && width === 390)
      test("a page that connects anew keeps what it read last for four seconds", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the bound");
        await page.clock.install();
        await open(page, `/?project=${singleId}`, {}, connectsAnew);
        const card = page.locator(".single-agent-card");
        const badge = page
          .locator(".project-head .state-badge")
          .filter({ visible: true });
        // The agent's card, the line under it and «Лимиты агента».
        const said = page.locator(
          [
            ".single-agent-card > :is(.single-agent-idle, .ov-empty)",
            ".single-agent-waiting-none",
            '[data-block="agent-limits"] :is(.ov-empty, .no-account)',
          ].join(", "),
        );
        const known = ["", text.singleNothing, text.noAccount];
        await card
          .getByRole("button", { name: "Запустить агента", exact: true })
          .click();
        const start = card.getByRole("button", {
          name: "Запустить Claude Code",
          exact: true,
        });
        await expect(start).toBeEnabled();
        await expect(said).toContainText(known);

        // From here on only the case moves the page's clock.
        await page.clock.pauseAt(
          await page.evaluate(() => Date.now() + 10_000),
        );
        await again(page, "close");
        await page.clock.runFor(2_000);
        const strip = page.locator('[data-core="connecting"]');
        await expect(strip).toBeVisible();
        const passed = await page.evaluate(
          () =>
            Date.now() -
            (window as unknown as { ADE_AGAIN: Again }).ADE_AGAIN.closed,
        );
        await page.clock.runFor(3_900 - passed);
        await expect.soft(said).toContainText(known);
        await expect.soft(badge).not.toHaveText(text.away);
        // The open form did not ask the closed connection either.
        await expect
          .soft(card.getByText("Не удалось загрузить недавние сессии"))
          .toHaveCount(0);
        await frame(page, info.outputPath("ade-658-held-ru-390.png"));
        // A press is answered at once, and its button stays.
        await start.click({ timeout: 5_000 });
        // The words are the whole answer, without the error's own line.
        const answer = card.getByRole("alert");
        await expect(answer).toHaveText("Нет связи с ядром adehq");
        await expect(start).toBeEnabled();
        await expect(said).toContainText(known);
        await answer.scrollIntoViewIfNeeded();
        await frame(page, info.outputPath("ade-658-pressed-ru-390.png"));

        await page.clock.runFor(200);
        await expect(said).toHaveText([
          text.unknown,
          text.singleUnknown,
          text.unknown,
        ]);
        await expect(badge).toHaveText(text.away);
        // «нет данных» says it in the same card now.
        await expect(answer).toHaveCount(0);
        await frame(page, info.outputPath("ade-658-after-4s-ru-390.png"));
        await expect(strip).toBeVisible();

        await page.clock.resume();
        await again(page, "open");
        await expect(said).toContainText(known);
        await expect(badge).not.toHaveText(text.away);
        await expect(answer).toHaveCount(0);
      });

    // ADE-670. The forms are the same at every width and in every engine.
    if (language === "ru" && width === 390) {
      const night = "Claude, ночной";
      const parts = (page: Page) => {
        const form = page.locator(".single-agent-start:visible");
        return {
          badge: page
            .locator(".project-head .state-badge")
            .filter({ visible: true }),
          toggle: page
            .getByRole("button", { name: "Запустить агента", exact: true })
            .filter({ visible: true }),
          form,
          account: form.getByRole("combobox", { name: "Аккаунт", exact: true }),
          dialogue: form.getByRole("switch", { name: "Писать в диалоге" }),
          language: form
            .locator(".answer-language-field")
            .getByRole("combobox"),
        };
      };
      const pick = async (page: Page, field: Locator, name: string) => {
        await field.click();
        await page.getByRole("option", { name }).click();
        await expect(field).toContainText(name);
      };
      const tenSecondsAway = async (page: Page, meanwhile?: () => unknown) => {
        const { badge } = parts(page);
        const strip = page.locator('[data-core="connecting"]');
        await again(page, "close");
        await expect(strip).toBeVisible({ timeout: 10_000 });
        await page.clock.fastForward(10_000);
        await expect(badge).toHaveText(text.away);
        await meanwhile?.();
        await again(page, "open");
        await expect(badge).not.toHaveText(text.away);
        await expect(strip).toHaveCount(0);
      };

      for (const [place, path] of [
        ["Обзор", `/?project=${singleId}`],
        ["Терминалы", `/?project=${singleId}&tab=terminals`],
        ["Агенты", `/?project=${teamId}&tab=agents`],
      ] as const)
        test(`the start form on «${place}» comes back with what was chosen`, async ({
          page,
          browserName,
        }, info) => {
          test.skip(browserName !== "chromium", "one browser checks the forms");
          await page.clock.install();
          await open(page, path, { terminals: [] }, connectsAnew);
          const { toggle, form, account, dialogue, language } = parts(page);
          // A team's form stands open.
          if (place !== "Агенты") await toggle.click();
          await pick(page, account, night);
          await pick(page, language, "Английский");
          await dialogue.click();
          await expect(dialogue).toBeChecked();

          await tenSecondsAway(page, () => expect(form).toHaveCount(0));
          await expect(form).toBeVisible();
          await expect(account).toContainText(night);
          await expect(language).toHaveText("Английский");
          await expect(dialogue).toBeChecked();
          await frame(
            page,
            info.outputPath(`ade-670-back-${path.split("=").at(-1)}.png`),
          );

          if (place !== "Обзор") return;
          // Closed by the person, it forgets them.
          await toggle.click();
          await expect(form).toHaveCount(0);
          await toggle.click();
          await expect(account).not.toContainText(night);
          await expect(dialogue).not.toBeChecked();
        });

      test("the start form says that the chosen account is gone", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        await page.clock.install();
        await addLateAnswers(page);
        await open(page, `/?project=${singleId}`, {}, connectsAnew);
        const { toggle, form, account } = parts(page);
        const start = form.getByRole("button", {
          name: "Запустить Claude Code",
          exact: true,
        });
        await toggle.click();
        await pick(page, account, night);
        await expect(start).toBeEnabled();
        await tenSecondsAway(page);
        // The core sends what happened meanwhile, and no new snapshot.
        await publishEvent(page, "account.removed", 100, {
          account_id: nightAccount,
        });
        await expect(account).toContainText(night);
        await expect(account).toHaveAccessibleDescription("Аккаунт удалён");
        await expect(start).toBeDisabled();
        await frame(page, info.outputPath("ade-670-gone-ru-390.png"));
        await pick(page, account, "Claude, основной");
        await expect(start).toBeEnabled();
      });

      test("the form for a hand-run agent leaves nothing in the ordinary one", async ({
        page,
        browserName,
      }) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        const hand = {
          ...terminals.find(({ project_id }) => project_id === singleId)!,
          agent: undefined,
          accounts: undefined,
          hand_session: { client: "claude_code" as const },
        };
        await page.clock.install();
        await addLateAnswers(page);
        await open(
          page,
          `/?project=${singleId}`,
          { terminals: [hand] },
          connectsAnew,
        );
        const { toggle, form, language } = parts(page);
        const press = (name: string) =>
          page.getByRole("button", { name, exact: true }).click();
        // Without its account the session cannot be taken over.
        await press("Сделать агентом");
        await press("Запустить нового агента");
        await pick(page, language, "Английский");
        await tenSecondsAway(page);
        await expect(language).toHaveText("Английский");

        await publishEvent(page, "terminal.removed", 100, {
          terminal_id: hand.id,
        });
        await expect(form).toHaveCount(0);
        await toggle.click();
        await expect(language).toHaveText("Русский, как в интерфейсе");
      });

      test("the start form says that the chosen session is gone", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        const session = (id: string, title: string): Terminals_PastSession => ({
          client: "claude_code",
          session_id: id,
          account_id: mainAccount,
          worktree_id: null,
          title,
          last_activity: "2026-12-24T10:00:00Z",
          live: false,
          can_move_to_plan: false,
        });
        const newest = session(
          "49a74f00-4a17-442e-b4ca-d660142e17d2",
          "Добавить поиск",
        );
        const older = session(
          "49a74f00-4a17-442e-b4ca-d660142e17d3",
          "Проверить выгрузку",
        );
        const found = (sessions: Terminals_PastSession[]) =>
          page.evaluate((rows) => {
            (window as unknown as { ADE_AGAIN: Again }).ADE_AGAIN.sessions =
              rows;
          }, sessions);
        await page.clock.install();
        await open(page, `/?project=${singleId}`, {}, connectsAnew);
        await found([newest, older]);
        const { toggle, form } = parts(page);
        const row = (title: string) =>
          form.getByRole("button", { name: new RegExp(title) });
        const start = form.locator('button[type="submit"]');
        await toggle.click();
        await expect(row(newest.title)).toHaveAttribute("aria-pressed", "true");
        await row(older.title).click();
        await expect(start).toBeEnabled();

        await tenSecondsAway(page, () => found([newest]));
        await expect(row(older.title)).toContainText("Сессия не найдена");
        await expect(row(older.title)).toHaveAttribute("aria-pressed", "true");
        await expect(row(newest.title)).toHaveAttribute(
          "aria-pressed",
          "false",
        );
        await expect(start).toBeDisabled();
        await row(older.title).scrollIntoViewIfNeeded();
        await frame(page, info.outputPath("ade-670-gone-session-ru-390.png"));
        await row(newest.title).click();
        await expect(start).toBeEnabled();
        await expect(row(older.title)).toHaveCount(0);
      });

      test("«Добавить роль» keeps what was typed", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        const name = "Верстальщик";
        const task = "Своя первая задача, набранная до обрыва.";
        await page.clock.install();
        // Every connection sets the owner's pages, whose sections hold the form.
        await open(
          page,
          `/?project=${teamId}&tab=agents`,
          { ownerPages: true },
          connectsAnew,
        );
        const panel = page.getByRole("tabpanel", { name: "Агенты" });
        await panel
          .getByRole("button", { name: "Добавить роль", exact: true })
          .click();
        const form = panel.getByRole("form", { name: "Добавить роль" });
        const typed = {
          name: form.getByRole("textbox", { name: "Название роли" }),
          kind: form.getByRole("combobox", {
            name: "Кто это в команде",
            exact: true,
          }),
          task: form.getByLabel("Первое задание", { exact: true }),
        };
        await typed.name.fill(name);
        await pick(page, typed.kind, "Reviewer");
        await typed.task.fill(task);

        await tenSecondsAway(page);
        await expect(typed.name).toHaveValue(name);
        await expect(typed.kind).toHaveText("Reviewer");
        await expect(typed.task).toHaveValue(task);
        await frame(page, info.outputPath("ade-670-role-ru-390.png"));
      });

      // ADE-673.
      test("«Заменить агента» comes back with what was entered", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        await page.clock.install();
        await open(
          page,
          `/?project=${singleId}`,
          { terminals, handoverFiles: [] },
          connectsAnew,
        );
        const header = page
          .getByRole("region", { name: "Агент проекта" })
          .getByRole("region", { name: "Агент", exact: true });
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
            exact: true,
          })
          .click();
        const form = header.getByRole("form", { name: "Заменить агента" });
        const account = form.getByRole("combobox", {
          name: "Аккаунт",
          exact: true,
        });
        const language = form
          .locator(".answer-language-field")
          .getByRole("combobox");
        const fresh = form.getByRole("radio", {
          name: "Новая сессия с передачей контекста",
        });
        const more = form.getByRole("textbox", {
          name: "Что передать дополнительно",
        });
        const check = form.getByRole("checkbox", {
          name: "Показать перед запуском, что получит новый агент",
        });
        const said = "Сначала проверить выгрузку за декабрь.";
        await pick(page, account, night);
        await pick(page, language, "Английский");
        await fresh.check();
        await check.check();
        await more.fill(said);

        await tenSecondsAway(page, () => expect(form).toHaveCount(0));
        await expect(form).toBeVisible();
        await expect(account).toContainText(night);
        await expect(language).toHaveText("Английский");
        await expect(fresh).toBeChecked();
        await expect(check).toBeChecked();
        await expect(more).toHaveValue(said);
        await frame(page, info.outputPath("ade-673-replace-ru-390.png"));
      });

      test("an open start form is there when the page is loaded again", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        await open(page, `/?project=${singleId}`, { terminals: [] });
        const { toggle, form, account, dialogue, language } = parts(page);
        const loadAgain = async () => {
          await page.reload();
          await expect(page.locator("[data-ui-ready]")).toBeVisible();
          await expect(toggle).toBeVisible();
        };
        await toggle.click();
        await pick(page, account, night);
        await pick(page, language, "Английский");
        await dialogue.click();
        await expect(dialogue).toBeChecked();

        await loadAgain();
        await expect(form).toBeVisible();
        await expect(account).toContainText(night);
        await expect(language).toHaveText("Английский");
        await expect(dialogue).toBeChecked();
        await frame(page, info.outputPath("ade-673-start-ru-390.png"));

        // Closed by the person, it stays closed.
        await toggle.click();
        await expect(form).toHaveCount(0);
        await loadAgain();
        await expect(form).toHaveCount(0);
      });

      test("an open «Добавить роль» is there when the page is loaded again, until the role starts", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        await open(page, `/?project=${teamId}&tab=agents`, {
          launches: ["started"],
          // As the core does: the client's default account answers `account.resolve`.
          resolveNoAccount: true,
        });
        const panel = page.getByRole("tabpanel", { name: "Агенты" });
        const add = panel.getByRole("button", {
          name: "Добавить роль",
          exact: true,
        });
        const form = panel.getByRole("form", { name: "Добавить роль" });
        const typed = {
          name: form.getByRole("textbox", { name: "Название роли" }),
          kind: form.getByRole("combobox", {
            name: "Кто это в команде",
            exact: true,
          }),
          task: form.getByLabel("Первое задание", { exact: true }),
        };
        const name = "Проверка выгрузки";
        const task = "Сверь выгрузку за декабрь с отчётом.";
        await add.click();
        await typed.name.fill(name);
        await pick(page, typed.kind, "Reviewer");
        await typed.task.fill(task);

        await page.reload();
        await expect(typed.name).toHaveValue(name);
        await expect(typed.kind).toHaveText("Reviewer");
        await expect(typed.task).toHaveValue(task);
        await frame(page, info.outputPath("ade-673-role-ru-390.png"));

        await form
          .getByRole("button", { name: "Запустить", exact: true })
          .click();
        await expect(form).toHaveCount(0);
        await page.reload();
        await expect(add).toBeVisible();
        await expect(form).toHaveCount(0);
      });

      // ADE-689.
      test("a role whose agent could not start gives its place to the next press", async ({
        page,
        browserName,
      }, info) => {
        test.skip(browserName !== "chromium", "one browser checks the forms");
        await open(page, `/?project=${teamId}&tab=agents`, {
          launches: ["spawn_failed", "started"],
          // As the core does: the client's default account answers `account.resolve`.
          resolveNoAccount: true,
        });
        const panel = page.getByRole("tabpanel", { name: "Агенты" });
        const form = panel.getByRole("form", { name: "Добавить роль" });
        const name = form.getByRole("textbox", { name: "Название роли" });
        const start = form.getByRole("button", {
          name: "Запустить",
          exact: true,
        });
        const row = (title: string) =>
          panel.locator(".agent-row").filter({ hasText: title });
        const tab = (title: string) =>
          page
            .locator('.terminal-tabs [role="tab"]')
            .filter({ hasText: title });
        const before = "Проверка выгрузки";
        const after = "Сверка отчётов";
        await panel
          .getByRole("button", { name: "Добавить роль", exact: true })
          .click();
        await name.fill(before);
        await start.click();
        await expect(row(before)).toHaveCount(1);
        await expect(panel.locator(".core-role-refusal")).toBeVisible();
        await frame(page, info.outputPath("ade-689-failed-ru-390.png"));

        await name.fill(after);
        await start.click();
        await expect(form).toHaveCount(0);
        await expect(row(after)).toHaveCount(1);
        await expect(row(before)).toHaveCount(0);
        await frame(page, info.outputPath("ade-689-renamed-ru-390.png"));
        await page.getByRole("tab", { name: "Терминалы" }).click();
        await expect(tab(after)).toHaveCount(1);
        await expect(tab(before)).toHaveCount(0);

        const sent = (await controlRequests(page)).filter(
          ({ op }) => op === "agent.start" || op === "role.remove",
        );
        expect(sent.map(({ op }) => op)).toEqual([
          "agent.start",
          "role.remove",
          "agent.start",
        ]);
      });
    }

    test("a page that connects anew keeps the rows of the list", async ({
      page,
    }, info) => {
      await page.clock.install();
      await open(page, "/", {}, connectsAnew);
      const list = page.locator(".rail .project-list");
      const rows = list.getByRole("listitem");
      const card = page.locator(`.project-item[data-project-id="${teamId}"]`);
      const active = page.getByRole("button", { name: text.filter });
      const counts = card.locator(".project-item-counts");
      const height = () =>
        list.evaluate((element) => element.getBoundingClientRect().height);
      await active.click();
      await expect(rows).toHaveCount(1);
      await expect(counts).toContainText(text.running);
      const before = await height();

      await again(page, "close");
      await expect(page.locator('[data-core="connecting"]')).toBeVisible({
        timeout: 10_000,
      });
      // ADE-658: until then what was read last stands.
      await page.clock.fastForward(4_000);
      await expect
        .soft(card.locator(".project-item-line"))
        .toHaveText(text.line);
      await expect
        .soft(card.locator(".project-dot"))
        .toHaveAttribute("data-tone", "idle");
      // The choice and the rows are those of the last answer.
      await expect.soft(rows).toHaveCount(1);
      await expect.soft(active).toHaveAttribute("aria-pressed", "true");
      await expect.soft(active).toBeEnabled();
      await expect.soft(active.locator(".count")).toHaveText("1");
      expect.soft(await height()).toBe(before);
      await frame(
        page,
        info.outputPath(`ade-651-anew-list-${language}-${String(width)}.png`),
      );

      await again(page, "open");
      await expect(counts).toContainText(text.running);
      await expect(rows).toHaveCount(1);
      await expect(active).toHaveAttribute("aria-pressed", "true");
    });
  });
