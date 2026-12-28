import { expect, test } from "@playwright/test";
import {
  accounts,
  addControlCore,
  mainAccount,
  roles,
  spareAccount,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

test.use({ timezoneId: "UTC" });

const now = new Date("2026-12-28T10:00:00.000Z");
const stoppedAt = "2026-12-28T09:58:00.000Z";
const reset = "2026-12-29T12:30:00.000Z";

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1200],
  ["en", 390],
] as const) {
  test(`ADE-1085 tomorrow's reset ${language} at ${width}`, async ({
    page,
  }) => {
    const russian = language === "ru";
    const accountName = russian ? "Claude, резервный" : "Claude, spare";
    const title = russian ? "Разработчик" : "Developer";
    const source = terminals[0]!;
    const agent = {
      ...source.agent!,
      state: "ended" as const,
      state_since: stoppedAt,
      session: {
        ...source.agent!.session,
        verification: "verified" as const,
        resumable: true,
      },
      gate_stop: {
        gate: "vendor_limit" as const,
        limit_percent: 100,
        percent: 100,
        window: "five_hour" as const,
        resets_at: "2026-12-29T14:00:00.000Z",
      },
    };
    await page.setViewportSize({ width, height: width === 390 ? 1100 : 900 });
    await page.clock.setFixedTime(now);
    await page.addInitScript(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [
        {
          ...accounts.find(({ id }) => id === mainAccount)!,
          overage: "possible",
          label: russian ? "Claude, основной" : "Claude, primary",
        },
        {
          ...accounts.find(({ id }) => id === spareAccount)!,
          overage: "none",
          label: accountName,
        },
      ],
      terminals: [
        {
          ...source,
          title,
          title_user: title,
          agent,
          state: "exited",
          limit_goes_on: true,
          exit: {
            reason: "core_stop",
            status: { kind: "unix_code", code: 0 },
            forced: false,
            at: stoppedAt,
          },
        },
      ],
      roles: roles.map((role) =>
        role.id === workerRole
          ? {
              ...role,
              title,
              state: agent.state,
              session: agent.session,
              control: {
                ...role.control!,
                started_by: { kind: "owner" },
                launch: {
                  state: "exited",
                  generation: source.generation,
                  spawned_at: "2026-12-28T09:00:00.000Z",
                  at: stoppedAt,
                },
              },
            }
          : role,
      ),
      dialogueTurn: null,
      dialogueItems: [],
      recovery: {
        [workerRole]: {
          on_reboot: true,
          on_reset: true,
          on_crash: false,
          pm_role_id: null,
          authority: "ade",
          revision: 1,
          duty_role_id: null,
          state: "waiting",
          cause: "reset",
          attempts: 0,
          waiting: "limit",
          next_check_at: "2026-12-28T10:15:00.000Z",
          deadline_at: "2026-12-30T10:00:00.000Z",
          waiting_reset_account_id: spareAccount,
          waiting_reset_at: reset,
          last: null,
        },
      },
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const head = page.locator(".project-terminals > .terminal-head");
    const dateFormat = new Intl.DateTimeFormat(russian ? "ru-RU" : "en-US", {
      timeZone: "UTC",
      day: "numeric",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    });
    const date = dateFormat.format(new Date(reset));
    const line = russian
      ? `adehq запустит агента снова, следующая попытка на «${accountName}»: ${date}`
      : `adehq will start the agent again, next attempt on “${accountName}”: ${date}`;
    const state = head
      .locator(".role-tab-state:visible")
      .filter({ hasText: line });
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    await expect(state).toHaveText(line);
    await expect(state).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    expect(
      await state.evaluate(
        (element) => element.scrollWidth - element.clientWidth,
      ),
    ).toBeLessThanOrEqual(1);
    const ownReset = dateFormat.format(new Date(agent.gate_stop.resets_at));
    await expect(head.locator(".role-tab-gate")).toHaveText(
      russian
        ? "Лимит аккаунта «Claude, основной» исчерпан, сброс " + ownReset + "."
        : "Account “Claude, primary” reached its limit. It resets " +
            ownReset +
            ".",
    );

    await page.goto(`/?project=${teamId}&tab=agents`);
    await expect(
      page.locator(".agent-row-state").getByText(line, { exact: true }),
    ).toBeVisible();
  });
}
