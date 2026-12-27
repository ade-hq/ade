import { expect, test } from "@playwright/test";
import type { Common_RoleRecovery } from "../src/ipc/wire.generated";
import {
  addControlCore,
  accounts,
  ago,
  mainAccount,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";

const recovered: Common_RoleRecovery = {
  on_reboot: true,
  on_reset: false,
  on_crash: false,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "idle",
  cause: null,
  attempts: 0,
  waiting: null,
  next_check_at: null,
  deadline_at: null,
  last: {
    outcome: "recovered",
    cause: "reboot",
    reason: "fresh_after_billing_with_context",
    replacement_generation: 2,
    at: ago(1),
  },
};

const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const source = terminals[0]!;
const account = accounts.find((row) => row.id === mainAccount)!;
const role = roles.find((row) => row.id === workerRole)!;
const agent = {
  ...source.agent!,
  client: "codex" as const,
  model: "gpt-6.2-sol",
  state: "ended" as const,
  state_since: ago(2),
  notes: [],
  session: {
    ...source.agent!.session,
    client: "codex" as const,
    verification: "verified" as const,
    resumable: true,
    bound_at: ago(2),
  },
};

for (const [language, width, height] of [
  ["ru", 390, 844],
  ["en", 390, 844],
  ["ru", 1200, 900],
] as const) {
  test.describe(`${language} at ${width}`, () => {
    test.use({
      locale: language === "ru" ? "ru-RU" : "en-US",
      viewport: { width, height },
    });
    test(`the stopped tab names the account that could incur extra charges, ${language} ${width}`, async ({
      page,
    }, info) => {
      const previousReply =
        language === "ru"
          ? "Проверил форму оплаты. Осталось проверить сообщение об ошибке."
          : "I checked the payment form. The error message still needs a check.";
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: accounts.map((row) =>
          row.id === mainAccount
            ? {
                ...account,
                client: "codex",
                label: language === "ru" ? "Codex, основной" : "Codex, primary",
                home: { ...account.home, origin: "adopted" },
                sign_in: { ...account.sign_in, method: "chatgpt" },
              }
            : row,
        ),
        roles: roles.map((row) =>
          row.id === workerRole
            ? {
                ...role,
                client: agent.client,
                model: agent.model,
                session: agent.session,
                state: agent.state,
                control: {
                  ...role.control!,
                  launch: {
                    state: "exited",
                    generation: source.generation,
                    spawned_at: ago(10),
                    at: agent.state_since,
                  },
                },
              }
            : row,
        ),
        terminals: [
          {
            ...source,
            shell: { program: "/usr/bin/codex", args: [] },
            accounts: [
              { client: "codex", account_id: mainAccount, resolved_by: "role" },
            ],
            agent,
            state: "exited",
            exit: {
              status: { kind: "unix_code", code: 1 },
              reason: "core_stop",
              forced: false,
              at: ago(2),
            },
          },
        ],
        dialogueTurn: null,
        dialogueRead: {
          state: "available",
          client: agent.client,
          session_id: agent.session.id!,
          generation: source.generation,
          items: [
            {
              kind: "message",
              offset: 0,
              n: 0,
              role: "user",
              text:
                language === "ru"
                  ? "Проверь форму оплаты картой."
                  : "Check the card payment form.",
              at: ago(5),
              truncated: false,
            },
            {
              kind: "message",
              offset: 100,
              n: 0,
              role: "assistant",
              text: previousReply,
              at: ago(4),
              truncated: false,
            },
          ],
          start: 0,
          end: 200,
          size: 200,
          older: false,
          more: false,
        },
        recovery: {
          [workerRole]: {
            ...recovered,
            last: {
              outcome: "failed",
              cause: "reboot",
              reason: "successor_charges",
              at: ago(1),
              successor_charges: {
                possible: { names: ["Evening"], more: 0 },
                unchecked: { names: ["Spare"], more: 0 },
              },
            },
          },
        },
      });
      await page.goto(url);
      await expect(page.locator("html")).toHaveAttribute("lang", language);
      const header = page.locator(".project-terminals .role-tab-header");
      const line = header.getByText(
        language === "ru"
          ? "Агент не восстановлен: не удалось подтвердить, что за прежний разговор платит подписка, а на «Evening» возможна доплата, на «Spare» она не проверена. Запустите агента сами."
          : "The agent was not restored: it could not be confirmed that a subscription pays for the previous conversation, and extra charges are possible on “Evening” and were not checked on “Spare”. Start the agent yourself.",
        { exact: true },
      );
      await expect(header).toBeVisible();
      if (width === 1200) {
        await expect(
          page.getByRole("log").getByText(previousReply),
        ).toBeVisible();
      }
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-1074-recovery-${language}-${width}.png`),
        animations: "disabled",
      });
      await expect(line).toBeVisible();
    });
  });
}
