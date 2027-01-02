// ADE-536: adehq restarts a role in a terminal by itself after its limit has
// reset (docs/contracts/recovery.md). When something keeps it from that, the
// offer and the row in «Обзор» say what; when it did, the role's recovery says
// when.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_RestartObstacle,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  publishTerminal,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const labels = {
  ru: {
    line: "Лимит аккаунта «Claude, основной» сброшен, но агент ещё не продолжил. Напишите ему или нажмите «Перезапустить и продолжить».",
    why: (reason: string) => `adehq не перезапустил его сам: ${reason}.`,
    button: "Перезапустить и продолжить",
    more: "Ещё действия",
    menu: "Восстановление",
    form: "Восстановление без вас",
    restarted: /^adehq перезапустил роль после сброса лимита, .*\d{1,2}:\d{2}/,
    restartedOn: (day: number) =>
      new RegExp(
        `^adehq перезапустил роль после сброса лимита, ${String(day)} \\p{L}+\\.?, \\d{2}:\\d{2}$`,
        "u",
      ),
    reasons: {
      off: "перезапуск после сброса лимита выключен в настройках роли",
      other_authority: "роль возвращает не adehq",
      unsupported: "Claude Code нельзя перезапустить с сообщением",
      unverified: "сессия не подтверждена",
      metered: "работа на этом аккаунте может стоить денег",
      extra_charges_unchecked: "не удалось проверить, возможна ли доплата",
      account_held: "аккаунт на паузе",
      home: "папка аккаунта недоступна",
      already_restarted: "после этого сброса его уже перезапускали",
      typed: "после остановки в терминале печатали",
      unsent:
        "в терминале может быть неотправленный текст или сообщение в очереди",
      background: "работает фоновая команда агента",
      background_unknown: "неизвестно, остались ли фоновые команды",
      limit_again: "лимит аккаунта снова исчерпан",
      no_reading: "нет свежих данных о лимите",
      sign_in_unanswered: "Claude Code не ответил, кто вошёл в аккаунт",
      gate: "достигнут потолок аккаунта или предел проекта",
      paused: "проект на паузе",
      refused: "запуск сейчас не разрешён",
    },
  },
  en: {
    line: "The limit of account “Claude, основной” has reset, but the agent has not gone on yet. Write to it or press “Restart and go on”.",
    why: (reason: string) => `adehq did not restart it by itself: ${reason}.`,
    button: "Restart and go on",
    more: "More actions",
    menu: "Recovery",
    form: "Unattended recovery",
    restarted: /^adehq restarted the role after a limit reset, .*\d{1,2}:\d{2}/,
    restartedOn: (day: number) =>
      new RegExp(
        `^adehq restarted the role after a limit reset, \\p{L}+ ${String(day)}, \\d{2}:\\d{2}$`,
        "u",
      ),
    reasons: {
      off: "restart after a limit reset is off in the role's settings",
      other_authority: "adehq is not the one who brings this role back",
      unsupported: "Claude Code cannot be restarted with a message",
      unverified: "the session is not confirmed",
      metered: "work on this account can cost money",
      extra_charges_unchecked:
        "could not check whether there are extra charges",
      account_held: "the account is on hold",
      home: "the account's folder is not usable",
      already_restarted: "it was already restarted after this reset",
      typed: "someone typed in the terminal after the agent stopped",
      unsent: "the terminal may hold unsent text or a queued message",
      background: "the agent's background command is still running",
      background_unknown:
        "it is not known whether background commands are left",
      limit_again: "the account's limit is used up again",
      no_reading: "there is no fresh limit reading",
      sign_in_unanswered:
        "Claude Code did not say who is signed in to the account",
      gate: "the account's ceiling or the project's limit is reached",
      paused: "the project is paused",
      refused: "a start is not allowed right now",
    },
  },
} satisfies Record<
  string,
  // That the limit refused again is a whole line of its own, not a reason after the general one.
  {
    reasons: Record<
      Exclude<Common_RestartObstacle, "limit_refused_again">,
      string
    >;
  } & Record<string, unknown>
>;

/** The worker's tab, which stands after its limit has reset. */
function stands(obstacle?: Common_RestartObstacle): Common_Terminal {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    waits: {
      id: "limit_reset:1:1796720400000",
      reason: "limit_reset",
      since: ago(90),
      ...(obstacle ? { obstacle } : {}),
    },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
}

for (const width of [390, 1024, 1200, 1440] as const)
  for (const language of ["ru", "en"] as const) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;

    const open = async (
      page: Page,
      url: string,
      tab: Common_Terminal,
      own: Partial<Parameters<typeof addControlCore>[1]> = {},
    ) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const setup = nothingWaits();
      setup.waiting.terminals = [tab];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...own,
        ...setup,
      });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await page.goto(url);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
    };
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(`ade-536-${name}-${at}.png`),
        animations: "disabled",
      });
    };
    const row = (page: Page) =>
      page.locator(`[data-waiting="${workerTerminal}"]`);
    const offer = (page: Page) =>
      page.locator(".role-tab-header .role-tab-limit");

    test(`the row and the offer say why adehq did not restart it, ${at}`, async ({
      page,
    }, info) => {
      // The longest of the Russian reasons.
      await open(page, "/?section=overview", stands("unsent"));
      await expect(row(page).locator(".waiting-where")).toContainText(
        ` · ${text.reasons.unsent}`,
      );
      await frame(page, info, "row");
      await row(page).getByRole("button").click();
      await expect(offer(page).locator("p")).toHaveText(
        `${text.line} ${text.why(text.reasons.unsent)}`,
      );
      const button = offer(page).getByRole("button", { name: text.button });
      await expect(button).toBeEnabled();
      // The words of the button stay whole beside the longer line.
      expect(
        await button.evaluate((one) => one.scrollWidth <= one.clientWidth),
      ).toBe(true);
      await frame(page, info, "offer");
    });

    // What neither a width nor a language changes runs once.
    if (language === "ru" && width === 390)
      test(
        `each reason has its words, and none is made up, ${at}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
          await open(page, url, stands());
          await expect(offer(page).locator("p")).toHaveText(text.line);
          for (const [obstacle, reason] of Object.entries(text.reasons)) {
            await publishTerminal(
              page,
              stands(obstacle as Common_RestartObstacle),
            );
            await expect(offer(page).locator("p")).toHaveText(
              `${text.line} ${text.why(reason)}`,
            );
          }
          // The obstacle has passed.
          await publishTerminal(page, stands());
          await expect(offer(page).locator("p")).toHaveText(text.line);
        },
      );

    /** The worker's recovery, open in its tab. */
    const recoveryForm = async (page: Page, restarted_at?: string) => {
      const works = terminals.find((item) => item.id === workerTerminal)!;
      const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
      const recovery = {
        on_reboot: false,
        on_reset: true,
        on_crash: false,
        pm_role_id: null,
        authority: "ade" as const,
        revision: 1,
        duty_role_id: null,
        state: "idle" as const,
        cause: null,
        attempts: 0,
        waiting: null,
        next_check_at: null,
        deadline_at: null,
        last: null,
        ...(restarted_at ? { restarted_at } : {}),
      };
      await open(page, url, works, { recovery: { [workerRole]: recovery } });
      const header = page.locator(".project-terminals .role-tab-header");
      const form = header.getByRole("form", { name: text.form });
      await header.getByRole("button", { name: text.more }).click();
      await header.getByRole("button", { name: text.menu }).click();
      await expect(form).toBeVisible();
      return form;
    };
    const whole = (line: Locator) =>
      line.evaluate((one) => one.scrollWidth <= one.clientWidth + 1);

    test(`the recovery says when adehq restarted the role, ${at}`, async ({
      page,
    }, info) => {
      const before = await recoveryForm(page);
      await expect(before.locator("[data-restarted]")).toHaveCount(0);

      const form = await recoveryForm(page, ago(30));
      const line = form.locator("[data-restarted]");
      await expect(line).toHaveText(text.restarted);
      expect(await whole(line)).toBe(true);
      await line.scrollIntoViewIfNeeded();
      await frame(page, info, "history");
    });

    // The longest form of the line, so on the narrowest screen.
    if (width === 390)
      test(`the recovery names the day of a restart that was not today, ${language}`, async ({
        page,
      }) => {
        const yesterday = ago(24 * 60);
        const form = await recoveryForm(page, yesterday);
        const line = form.locator("[data-restarted]");
        await expect(line).toHaveText(
          text.restartedOn(new Date(yesterday).getDate()),
        );
        expect(await whole(line)).toBe(true);
      });
  }
