// ADE-474: Codex asks about ADE's hooks at its first start on an account. The
// start forms say so before the start, the role waits for the person while the
// question is open, and a move names an account without the approval. The core
// is the bridge of `control-core.ts`: no real core, client or account.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  agentRole,
  agentTerminal,
  ago,
  keyAccount,
  leadRole,
  mainAccount,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const approvedAccount = "01a254bc-f780-7004-8004-5eed00000474";

const labels = {
  ru: {
    agents: "Агенты",
    add: "Добавить роль",
    client: "Клиент",
    account: "Аккаунт",
    openStart: "Запустить агента",
    answer: "Ответить Codex о хуках adehq",
    nothing: "Ждёт вас: ничего",
    asking: "Codex, новый",
    approved: "Codex, основной",
    worker: "Разработчик",
    question:
      "При запуске Codex спросит о хуках adehq: подтвердите доверие, и adehq будет видеть, чем занят агент и когда он ждёт вас.",
    asks: "Агент ждёт вашего ответа: Codex спрашивает, доверять ли хукам adehq. Ответьте во вкладке агента: через хуки adehq видит, чем занят агент.",
    skipped:
      "Codex, новый · В этом аккаунте Codex ещё не подтвердил хуки adehq.",
  },
  en: {
    agents: "Agents",
    add: "Add role",
    client: "Client",
    account: "Account",
    openStart: "Start the agent",
    answer: "Answer Codex about adehq's hooks",
    nothing: "Waiting for you: nothing",
    asking: "Codex, new",
    approved: "Codex, main",
    worker: "Developer",
    question:
      "At the start Codex will ask about adehq's hooks: trust them, and adehq will see what the agent is doing and when it waits for you.",
    asks: "The agent waits for your answer: Codex asks whether to trust adehq's hooks. Answer in the agent's tab: through the hooks adehq sees what the agent is doing.",
    skipped:
      "Codex, new · Codex has not approved adehq's hooks in this account.",
  },
} as const;

type Language = keyof typeof labels;

/** Codex on two accounts: the new one asks, the other has the approval. */
function codexAccounts(language: Language): ControlSetup["accounts"] {
  const text = labels[language];
  const codex = accounts.find((item) => item.id === keyAccount)!;
  return [
    accounts.find((item) => item.id === mainAccount)!,
    { ...codex, label: text.asking },
    { ...codex, id: approvedAccount, label: text.approved },
  ];
}

async function open(
  page: Page,
  language: Language,
  path: string,
  setup: Partial<ControlSetup> = {},
) {
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: codexAccounts(language),
    hooksQuestion: [keyAccount],
    ...setup,
  });
  await page.goto(path);
  await expect(page.locator("html")).toHaveAttribute("lang", language);
}

async function choose(page: Page, scope: Locator, field: string, name: string) {
  await scope.getByRole("combobox", { name: field, exact: true }).click();
  await page.getByRole("option", { name, exact: true }).click();
}

/** A role's tab with Codex on the new account: the worker's, unless named. */
function codexTab(
  language: Language,
  agent: Partial<NonNullable<Common_Terminal["agent"]>>,
  tab: Partial<Common_Terminal> = {},
  ids = { terminal: workerTerminal, role: workerRole },
): Pick<ControlSetup, "roles" | "terminals" | "dialogueRead"> {
  const title = labels[language].worker;
  const source = terminals.find((item) => item.id === ids.terminal)!;
  const role = roles.find((item) => item.id === ids.role)!;
  return {
    terminals: [
      {
        ...source,
        title,
        title_user: title,
        accounts: [
          { client: "codex", account_id: keyAccount, resolved_by: "role" },
        ],
        ...tab,
        agent: {
          ...source.agent!,
          client: "codex",
          model: null,
          state_since: ago(1),
          ...agent,
          session: {
            ...source.agent!.session,
            client: "codex",
            verification: "pending",
            ...agent.session,
          },
        },
      },
    ],
    roles: [
      {
        ...role,
        title,
        client: "codex",
        model: null,
        control: { ...role.control!, launch: null },
      },
    ],
    dialogueRead: {
      state: "unavailable",
      client: "codex",
      reason: "session_pending",
    },
  };
}

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1440]) {
    const frame = async (page: Page, info: TestInfo, place: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-474-${place}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test.describe(`${language} at ${String(width)}px`, () => {
      test.use({ viewport: { width, height: width === 390 ? 844 : 950 } });

      test("a new role: only the account that asks has the sentence", async ({
        page,
      }, info) => {
        await open(page, language, `/?project=${teamId}&tab=agents`);
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        const form = panel.getByRole("form", { name: text.add });
        const sentence = form.locator(".hooks-question");
        await expect(sentence).toHaveCount(0);
        await choose(page, form, text.client, "Codex");
        await choose(page, form, text.account, text.asking);
        await expect(sentence).toHaveText(text.question);
        await sentence.scrollIntoViewIfNeeded();
        await frame(page, info, "role-form");
        await choose(page, form, text.account, text.approved);
        await expect(sentence).toHaveCount(0);
        await frame(page, info, "role-form-approved");
      });

      test("the single agent's start says it too", async ({ page }, info) => {
        await open(page, language, `/?project=${singleId}`, {
          terminals: [],
          roles: roles.filter((item) => item.id !== agentRole),
        });
        await page
          .locator(".single-agent")
          .getByRole("button", { name: text.openStart, exact: true })
          .click();
        const form = page.locator(".single-agent-start");
        const sentence = form.locator(".hooks-question");
        await choose(page, form, text.client, "Codex");
        await choose(page, form, text.account, text.asking);
        await expect(sentence).toHaveText(text.question);
        await sentence.scrollIntoViewIfNeeded();
        await frame(page, info, "agent-form");
        await choose(page, form, text.account, text.approved);
        await expect(sentence).toHaveCount(0);
      });

      test("a role that starts at one press says it in its row", async ({
        page,
      }, info) => {
        const lead = roles.find((item) => item.id === leadRole)!;
        const waiting: Common_AdapterRole = {
          ...lead,
          client: "codex",
          model: null,
        };
        await open(page, language, `/?project=${teamId}&tab=agents`, {
          terminals: [],
          roles: [
            waiting,
            { ...waiting, id: workerRole, key: "dev-2", title: text.worker },
          ],
          hooksQuestion: [leadRole],
        });
        const rows = page.locator(".roster-item");
        await expect(rows).toHaveCount(2);
        const asking = rows.filter({
          has: page.locator('[data-role-key="lead"]'),
        });
        await expect(asking.locator(".hooks-question")).toHaveText(
          text.question,
        );
        await expect(page.locator(".hooks-question")).toHaveCount(1);
        await frame(page, info, "roster");
      });

      test("the role waits for the person while Codex asks", async ({
        page,
      }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          codexTab(language, {
            state: "waiting_approval",
            notes: ["hooks_pending", "session_pending"],
          }),
        );
        const line = page.locator(".role-tab-header [data-hook-status]");
        await expect(line).toHaveAttribute(
          "data-hook-status",
          "asks_about_hooks",
        );
        await expect(line.locator("p")).toHaveText(text.asks);
        await frame(page, info, "asks");
      });

      test("the overview's waiting list names the question until it closes", async ({
        page,
      }, info) => {
        const ids = { terminal: agentTerminal, role: agentRole };
        const asking = codexTab(
          language,
          {
            state: "waiting_approval",
            notes: ["hooks_pending", "session_pending"],
          },
          {},
          ids,
        );
        await open(page, language, `/?project=${singleId}`, asking);
        const overview = page.locator(".project-panel-overview");
        const entry = overview.locator(".ov-agent-waiting .ov-row-main");
        await expect(entry).toHaveText(text.answer);
        await entry.scrollIntoViewIfNeeded();
        await frame(page, info, "waiting-list");
        // Codex closed the question; its approval is saved, no message yet.
        const answered = codexTab(
          language,
          { state: "unknown", notes: ["session_pending"] },
          {},
          ids,
        );
        await publishTerminal(page, answered.terminals![0]!);
        await expect(overview.locator(".ov-agent-waiting")).toHaveCount(0);
        await expect(overview.locator(".single-agent-waiting-none")).toHaveText(
          text.nothing,
        );
      });

      test("the new project's closed row says it for the role that starts now", async ({
        page,
      }, info) => {
        // The first two steps are answered; both roles take the new account.
        await page.addInitScript((account) => {
          const pick = { client: "codex", account, model: "", prompt: null };
          sessionStorage.setItem(
            "ade.newProject",
            JSON.stringify({
              title: "Shop",
              folder: "shop",
              agents: { pm: pick, lead: pick },
            }),
          );
        }, keyAccount);
        await open(page, language, "/?new=agents", { createProject: true });
        const pm = page.locator('[data-agent="pm"]');
        const sentence = pm.locator(".hooks-question");
        await expect(sentence).toHaveText(text.question);
        await expect(pm.locator(".wizard-agent-fields")).toBeHidden();
        // The lead starts later, from the roster, which says it there.
        const lead = page.locator('[data-agent="lead"]');
        await expect(lead).toBeVisible();
        await expect(lead.locator(".hooks-question")).toHaveCount(0);
        await sentence.scrollIntoViewIfNeeded();
        await frame(page, info, "wizard");
        const settings = pm.locator("button[aria-expanded]").first();
        await settings.click();
        await choose(page, pm, text.account, text.approved);
        await settings.click();
        await expect(pm.locator(".wizard-agent-fields")).toBeHidden();
        await expect(sentence).toHaveCount(0);
      });

      test("a stopped automatic move names the missing approval", async ({
        page,
      }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          codexTab(
            language,
            { state: "at_limit" },
            {
              accounts: [
                {
                  client: "codex",
                  account_id: approvedAccount,
                  resolved_by: "role",
                },
              ],
              account_move_blocked: {
                block_id: "01a254bc-f780-7011-8011-5eed00000474",
                terminal_id: workerTerminal,
                role_id: workerRole,
                client: "codex",
                from_account_id: approvedAccount,
                evidence: {
                  signal: "codex_usage_limit_exceeded",
                  detail: "Limit reached",
                  reading: null,
                },
                skipped: [
                  { account_id: keyAccount, reason: "codex_trust_pending" },
                ],
                created_at: ago(1),
              },
            },
          ),
        );
        await expect(
          page.locator(".role-tab-notice li").filter({ hasText: text.asking }),
        ).toHaveText(text.skipped);
        await frame(page, info, "move-passed-over");
      });
    });
  }
}
