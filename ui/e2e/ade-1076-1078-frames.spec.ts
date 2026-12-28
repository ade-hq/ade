import { expect, test } from "@playwright/test";
import type {
  Common_Account,
  Common_RoleRecovery,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  mainAccount,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  releaseAnswers,
} from "./support/late-answer";

const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const source = terminals[0]!;
const home = accounts.find((account) => account.id === mainAccount)!;
const sourceRole = roles.find((role) => role.id === workerRole)!;

const words = {
  ru: {
    locale: "ru-RU",
    start: "Запустить",
    dialogue: "Диалог",
    unknown: "adehq не знает, кто оплачивает работу.",
    paid: "Аккаунт платный: работа тратит деньги.",
    withContext: "Начата новая сессия, контекст ей передан.",
    withoutContext: "Начата новая сессия без контекста.",
    switched: "При переходе на Codex прежний разговор не продолжен.",
    unreadable:
      "Не восстановлен: прежний разговор не удалось прочитать. Перезапустите агента с новой сессией.",
    title: "Разработчик 2",
    task: "Проверь форму оплаты картой.",
    reply: "Проверил форму оплаты. Осталось проверить сообщение об ошибке.",
  },
  en: {
    locale: "en-US",
    start: "Start",
    dialogue: "Dialogue",
    unknown: "adehq does not know who pays for the work.",
    paid: "This account is paid: work costs money.",
    withContext: "A new session was started and given the context.",
    withoutContext: "A new session was started without the context.",
    switched:
      "The previous conversation was not continued when the agent switched to Codex.",
    unreadable:
      "Not recovered: the previous conversation could not be read. Restart the agent with a new session.",
    title: "Developer 2",
    task: "Check the card payment form.",
    reply: "I checked the payment form. The error message still needs a check.",
  },
} as const;

const scenes = [
  ["unknown-payer", "ru", 390],
  ["unknown-payer", "ru", 1200],
  ["unknown-payer", "en", 390],
  ["known-paid", "ru", 390],
  ["with-context", "ru", 390],
  ["with-context", "en", 390],
  ["without-context", "ru", 390],
  ["switched-to-codex", "ru", 390],
  ["unreadable", "ru", 390],
] as const;

for (const [scene, language, width] of scenes) {
  const copy = words[language];
  const name = `${scene}-${language}-${width}`;
  test.describe(name, () => {
    test.use({
      locale: copy.locale,
      viewport: { width, height: width === 390 ? 940 : 900 },
    });

    test("capture the Codex tab @webkit", async ({ page }, info) => {
      const payer = scene === "unknown-payer" || scene === "known-paid";
      const paid = scene === "known-paid";
      const stopped = payer || scene === "unreadable";
      const generation = stopped ? 1 : 2;
      const bound = ago(2);
      const account: Common_Account = {
        ...home,
        client: "codex",
        label: paid ? "Codex по ключу" : "Codex",
        kind: paid ? "api_key" : "subscription",
        overage: "none",
        home: { ...home.home, origin: "adopted" },
        sign_in: { ...home.sign_in, method: paid ? "apiKey" : "chatgpt" },
      };
      const binding = {
        client: "codex",
        account_id: account.id,
        resolved_by: "role",
      } as const;
      const agent = {
        ...source.agent!,
        client: "codex" as const,
        model: "gpt-6.2-sol",
        state: stopped ? ("ended" as const) : ("waiting_input" as const),
        state_since: bound,
        notes: [],
        session: {
          ...source.agent!.session,
          client: "codex" as const,
          verification: "verified" as const,
          resumable: true,
          bound_at: bound,
        },
      };
      const last: Common_RoleRecovery["last"] = payer
        ? null
        : scene === "unreadable"
          ? {
              outcome: "failed",
              cause: "reboot",
              reason: "handover_transcript_unavailable",
              at: ago(1),
            }
          : {
              outcome: "recovered",
              cause: "reboot",
              reason:
                scene === "with-context"
                  ? "fresh_after_billing_with_context"
                  : scene === "without-context"
                    ? "fresh_after_billing_without_context"
                    : null,
              ...(scene === "switched-to-codex"
                ? { fresh_session: { switched_to: "codex" as const } }
                : {}),
              replacement_generation: generation,
              at: ago(1),
            };
      if (payer) await addLateAnswers(page, "account.resolve");
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [account],
        roles: roles.map((role) =>
          role.id === workerRole
            ? {
                ...sourceRole,
                title: copy.title,
                client: agent.client,
                model: agent.model,
                session: agent.session,
                state: agent.state,
                control: {
                  ...sourceRole.control!,
                  launch: stopped
                    ? {
                        state: "exited",
                        generation,
                        spawned_at: ago(10),
                        at: bound,
                      }
                    : null,
                },
              }
            : role,
        ),
        terminals: [
          {
            ...source,
            title: copy.title,
            title_user: copy.title,
            shell: { program: "/usr/bin/codex", args: [] },
            accounts: [binding],
            generation,
            agent,
            state: stopped ? "exited" : "running",
            exit: stopped
              ? {
                  status: { kind: "unix_code", code: 0 },
                  reason: "core_stop",
                  forced: false,
                  at: bound,
                }
              : null,
          },
        ],
        recovery: {
          [workerRole]: {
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
            last,
          },
        },
        dialogueTurn: null,
        dialogueRead:
          scene === "unreadable"
            ? { state: "unavailable", client: "codex", reason: "file_missing" }
            : {
                state: "available",
                client: "codex",
                session_id: agent.session.id!,
                generation,
                items: payer
                  ? [
                      {
                        kind: "message",
                        offset: 0,
                        n: 0,
                        role: "user",
                        text: copy.task,
                        at: ago(4),
                        truncated: false,
                      },
                      {
                        kind: "message",
                        offset: 100,
                        n: 0,
                        role: "assistant",
                        text: copy.reply,
                        at: ago(3),
                        truncated: false,
                      },
                    ]
                  : [],
                start: 0,
                end: payer ? 200 : 0,
                size: payer ? 200 : 0,
                older: false,
                more: false,
              },
      });
      await page.goto(url);
      await expect(page.locator("html")).toHaveAttribute("lang", language);
      const header = page.locator(".project-terminals .role-tab-header");
      await expect(header).toBeVisible();
      if (!stopped) {
        await page
          .locator(".role-views")
          .getByRole("button", {
            name: copy.dialogue,
            exact: true,
          })
          .click();
      }
      if (payer) {
        await answerIsLate(page);
        await answerWith(page, "account.resolve", {
          account,
          binding,
          paid_elsewhere: { kind: paid ? "key" : "way" },
        });
        await releaseAnswers(page);
        const start = page.locator(".stopped-role").getByRole("button", {
          name: copy.start,
          exact: true,
        });
        await expect(start).toBeEnabled();
        await expect(start).toBeInViewport();
        if (paid) {
          await expect(
            header.getByText(copy.unknown, { exact: true }),
          ).toHaveCount(0);
          await expect(
            header.getByText(copy.paid, { exact: true }),
          ).toHaveCount(1);
        }
        await expect(
          header.getByText(paid ? copy.paid : copy.unknown, { exact: true }),
        ).toBeInViewport();
      } else {
        const sentence =
          scene === "with-context"
            ? copy.withContext
            : scene === "without-context"
              ? copy.withoutContext
              : scene === "switched-to-codex"
                ? copy.switched
                : copy.unreadable;
        await expect(header.getByText(sentence)).toBeInViewport();
      }
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`${name}.png`),
        animations: "disabled",
      });
    });
  });
}
