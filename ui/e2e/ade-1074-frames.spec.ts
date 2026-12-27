import { expect, test } from "@playwright/test";
import type { Common_RoleRecovery } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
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
const agent = {
  ...source.agent!,
  client: "codex" as const,
  model: "gpt-6.2-sol",
  state: "running" as const,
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
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        terminals: [
          {
            ...source,
            agent: { ...agent, state: "ended", state_since: ago(2) },
            state: "exited",
            exit: {
              status: { kind: "unix_code", code: 1 },
              reason: "core_stop",
              forced: false,
              at: ago(2),
            },
          },
        ],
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
      if (width === 390) {
        const details = header
          .locator(".role-details button[aria-expanded]")
          .first();
        await details.click();
      }
      await expect(line).toBeVisible();
      {
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(`ade-1074-recovery-${language}-${width}.png`),
          animations: "disabled",
        });
      }
    });
  });
}
