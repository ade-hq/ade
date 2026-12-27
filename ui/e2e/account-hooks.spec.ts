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
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
  pressThroughAnswer,
  sentTimes,
} from "./support/late-answer";

const approvedAccount = "01a254bc-f780-7004-8004-5eed00000474";

const labels = {
  ru: {
    agents: "Агенты",
    overview: "Обзор",
    add: "Добавить роль",
    client: "Программа агента",
    account: "Аккаунт",
    openStart: "Запустить агента",
    answer: "Ответить Codex о хуках adehq",
    nothing: "Ждёт вас: ничего",
    waits: "Разработчик: Codex спрашивает о хуках adehq",
    permission: "Разработчик: нужно ваше разрешение",
    inTerminal: "Ответьте в терминале",
    count: "Ждёт вас: 1",
    asking: "Codex, новый",
    approved: "Codex, основной",
    worker: "Разработчик",
    question:
      "При запуске Codex спросит о хуках adehq: подтвердите доверие, и adehq будет видеть, чем занят агент и когда он ждёт вас.",
    asks: "Агент ждёт вашего ответа: Codex спрашивает, доверять ли хукам adehq. Ответьте во вкладке агента: через хуки adehq видит, чем занят агент.",
    skipped:
      "Codex, новый · В этом аккаунте Codex ещё не подтвердил хуки adehq. Запустите в нём агента и подтвердите хуки, когда Codex спросит.",
  },
  en: {
    agents: "Agents",
    add: "Add role",
    client: "Agent program",
    account: "Account",
    openStart: "Start the agent",
    answer: "Answer Codex about adehq's hooks",
    nothing: "Waiting for you: nothing",
    permission: "Developer: your permission is needed",
    inTerminal: "Answer in the terminal",
    count: "Waiting for you: 1",
    asking: "Codex, new",
    approved: "Codex, main",
    worker: "Developer",
    question:
      "At the start Codex will ask about adehq's hooks: trust them, and adehq will see what the agent is doing and when it waits for you.",
    asks: "The agent waits for your answer: Codex asks whether to trust adehq's hooks. Answer in the agent's tab: through the hooks adehq sees what the agent is doing.",
    skipped:
      "Codex, new · Codex has not approved adehq's hooks in this account. Start an agent in it and trust the hooks when Codex asks.",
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

    /** The count beside «Обзор»; on a phone the panel is behind the menu. */
    const counted = async (
      page: Page,
      count: string,
      menuOpen?: () => Promise<void>,
    ) => {
      const said = ".section-count .visually-hidden";
      if (width >= 1200) {
        await expect(page.locator(`.workspace > .sections ${said}`)).toHaveText(
          count,
        );
        return;
      }
      await page.locator(".topbar-menu").click();
      const menu = page.locator("dialog.drawer[open]");
      await expect(menu.locator(said)).toHaveText(count);
      await menuOpen?.();
      await page.keyboard.press("Escape");
      await expect(menu).toHaveCount(0);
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
        const sentence = asking.locator(".hooks-question");
        await expect(sentence).toHaveText(text.question);
        await expect(page.locator(".hooks-question")).toHaveCount(1);
        await sentence.scrollIntoViewIfNeeded();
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

      // What no language changes runs in one.
      if (language === "ru")
        test("the section Overview lists and counts the role until the question closes", async ({
          page,
        }, info) => {
          await open(
            page,
            language,
            "/?section=overview",
            codexTab(language, {
              state: "waiting_approval",
              notes: ["hooks_pending", "session_pending"],
            }),
          );
          const row = page.locator(
            `[data-kind="permissions"] [data-waiting="${workerTerminal}"]`,
          );
          await expect(row.locator(".waiting-title")).toHaveText(
            labels.ru.waits,
          );
          await expect(row.locator(".waiting-where")).toContainText(
            text.inTerminal,
          );
          await expect(page.locator("[data-waiting]")).toHaveCount(1);
          await frame(page, info, "overview");
          await counted(page, text.count, () =>
            frame(page, info, "overview-menu"),
          );
          await row.getByRole("button").click();
          await expect(
            page.locator(".role-tab-header [data-hook-status] p"),
          ).toHaveText(text.asks);
          const address = new URL(page.url()).searchParams;
          expect(address.get("project")).toBe(teamId);
          expect(address.get("tab")).toBe("terminals");
          if (width < 1200) await page.locator(".topbar-menu").click();
          await page
            .locator(
              width < 1200 ? "dialog.drawer[open]" : ".workspace > .sections",
            )
            .getByRole("link", { name: labels.ru.overview, exact: true })
            .click();
          await expect(row).toBeVisible();
          const answered = codexTab(language, {
            state: "unknown",
            notes: ["session_pending"],
          });
          await publishTerminal(page, answered.terminals![0]!);
          await expect(page.locator("[data-waiting]")).toHaveCount(0);
          await expect(page.locator(".section-count")).toHaveCount(0);
        });

      test("Overview lists an approval asked in a raw terminal, not a wait for a message", async ({
        page,
      }) => {
        const states = {
          [workerTerminal]: "waiting_approval",
          [agentTerminal]: "waiting_input",
        } as const;
        await open(page, language, "/?section=overview", {
          terminals: terminals.map((item) => ({
            ...item,
            ...(item.id === workerTerminal
              ? { title: text.worker, title_user: text.worker }
              : {}),
            agent: {
              ...item.agent!,
              client: "claude_code",
              state: states[item.id as keyof typeof states],
              state_since: ago(1),
              notes: [],
            },
          })),
        });
        const row = page.locator(
          `[data-kind="permissions"] [data-waiting="${workerTerminal}"]`,
        );
        await expect(row.locator(".waiting-title")).toHaveText(text.permission);
        await expect(row.locator(".waiting-where")).toContainText(
          text.inTerminal,
        );
        await expect(page.locator("[data-waiting]")).toHaveCount(1);
        await counted(page, text.count);
        await row.getByRole("button").click();
        await expect(page.locator(".role-tab-header").first()).toBeVisible();
        const address = new URL(page.url()).searchParams;
        expect(address.get("project")).toBe(teamId);
        expect(address.get("tab")).toBe("terminals");
      });

      test("the single agent's overview names the question until it closes", async ({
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
        if (width === 390)
          expect(
            await entry.evaluate((item) => item.scrollWidth - item.clientWidth),
          ).toBeLessThanOrEqual(0);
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

// ADE-456: a Codex session moves only between accounts created in the app.
const moveLabels = {
  ru: {
    more: "Ещё действия",
    moveMenu: "Перенести сессию на другой аккаунт…",
    replaceMenu: "Заменить агента, модель или аккаунт…",
    move: "Перенести на другой аккаунт",
    replace: "Заменить агента",
    account: "Аккаунт",
    current: "Codex, рабочий",
    created: "Codex, резервный",
    adopted: "Codex, прежний",
    plain:
      "Эту сессию нельзя перенести: её аккаунт создан не в adehq и хранит сессии в своей папке. Новая сессия получит контекст прежней.",
    moves: "Разговор продолжится с того же места.",
    signedOut:
      "Перенести сессию пока некуда: в другие аккаунты без доплаты нужно сначала войти. Новая сессия получит контекст прежней.",
    onlyCreated:
      "Перенести сессию некуда: она переносится только между аккаунтами, созданными в adehq. Новая сессия получит контекст прежней.",
  },
  en: {
    more: "More actions",
    moveMenu: "Move session to another account…",
    replaceMenu: "Replace agent, model, or account…",
    move: "Move to another account",
    replace: "Replace agent",
    account: "Account",
    current: "Codex, work",
    created: "Codex, spare",
    adopted: "Codex, earlier",
    plain:
      "This session cannot move: its account was not created in adehq and keeps its sessions in its own folder. The new session will receive the previous session’s context.",
    moves: "The conversation will continue where it left off.",
    signedOut:
      "No other account can take this session yet: sign in to one of those without extra charges first. The new session will receive the previous session’s context.",
    onlyCreated:
      "No other account can take this session: it moves only between accounts created in adehq. The new session will receive the previous session’s context.",
  },
} as const;

const createdTarget = "01a254bc-f780-7004-8004-5eed00000456";
const adoptedTarget = "01a254bc-f780-7004-8004-5eed00000457";

for (const language of ["ru", "en"] as const) {
  const text = moveLabels[language];
  for (const width of [390, 1440]) {
    test.describe(`a Codex session at its limit, ${language} at ${String(width)}px`, () => {
      test.use({ viewport: { width, height: width === 390 ? 844 : 950 } });

      const frame = async (page: Page, info: TestInfo, name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(
            `ade-456-${name}-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      };

      const codex = (
        id: string,
        label: string,
        origin: "created" | "adopted",
      ) => {
        const base = accounts.find((item) => item.id === keyAccount)!;
        return {
          ...base,
          id,
          label,
          kind: "subscription" as const,
          home: { ...base.home, origin },
          sign_in: { ...base.sign_in, method: "chatgpt" },
        };
      };

      /** The role's header with «⋯» open. */
      const openMenu = async (
        page: Page,
        list: NonNullable<ControlSetup["accounts"]>,
      ) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            ...codexTab(language, {
              state: "at_limit",
              limit: {
                kind: "usage_limit",
                resets_at: null,
                source: "session_file",
              },
              session: {
                ...terminals[0]!.agent!.session,
                client: "codex",
                verification: "verified",
                resumable: true,
              },
            }),
            accounts: list,
          },
        );
        const header = page.locator(".project-terminals .role-tab-header");
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        const menu = header.getByRole("group", {
          name: text.more,
          exact: true,
        });
        const move = menu.getByRole("button", {
          name: text.moveMenu,
          exact: true,
        });
        const replace = menu.getByRole("button", {
          name: text.replaceMenu,
          exact: true,
        });
        return { header, move, replace };
      };

      test("the move offers only the account created in the app", async ({
        page,
      }, info) => {
        const { header, move: change } = await openMenu(page, [
          codex(keyAccount, text.current, "created"),
          codex(adoptedTarget, text.adopted, "adopted"),
          codex(createdTarget, text.created, "created"),
        ]);
        await change.click();
        const form = header.getByRole("form", { name: text.move, exact: true });
        const picker = form.getByRole("combobox", { name: text.account });
        await expect(picker).toHaveText(text.created);
        await picker.click();
        await expect(
          header
            .getByRole("listbox", { name: text.account })
            .getByRole("option"),
        ).toHaveText([text.created]);
        await frame(page, info, "move-targets");
      });

      test("a session on an account not created in the app says it cannot move", async ({
        page,
      }, info) => {
        const {
          header,
          move,
          replace: change,
        } = await openMenu(page, [
          codex(keyAccount, text.current, "adopted"),
          codex(createdTarget, text.created, "created"),
        ]);
        await expect(change).toBeEnabled();
        await expect(change).toHaveAccessibleDescription(text.plain);
        await expect(move).toHaveCount(0);
        await frame(page, info, "plain-source");
        await change.click();
        // No targets to move to: the item opens the handover instead.
        await expect(
          header.getByRole("form", { name: text.replace, exact: true }),
        ).toBeVisible();
        await expect(
          header.getByRole("form", { name: text.move, exact: true }),
        ).toHaveCount(0);
      });

      for (const state of ["signed_in", "signed_out"] as const)
        test(`with only such accounts left, ${state}, the move names the reason`, async ({
          page,
        }) => {
          const adopted = codex(adoptedTarget, text.adopted, "adopted");
          const { move, replace: change } = await openMenu(page, [
            codex(keyAccount, text.current, "created"),
            { ...adopted, sign_in: { ...adopted.sign_in, state } },
          ]);
          await expect(change).toHaveAccessibleDescription(text.onlyCreated);
          await expect(move).toHaveCount(0);
        });

      // ADE-482: the line under the item is in view, whole and heard once.
      for (const [name, state, said] of [
        ["one-line", "signed_in", text.moves],
        ["long", "signed_out", text.signedOut],
      ] as const) {
        test(`the menu shows a ${name} reason under its item`, async ({
          page,
        }, info) => {
          const target = codex(createdTarget, text.created, "created");
          const { header, move, replace } = await openMenu(page, [
            codex(keyAccount, text.current, "created"),
            // Its origin bars this one; the sign-in is the reason to name.
            codex(adoptedTarget, text.adopted, "adopted"),
            { ...target, sign_in: { ...target.sign_in, state } },
          ]);
          const menu = header.locator(".role-tab-menu");
          const change = name === "long" ? replace : move;
          const line = change
            .locator("xpath=..")
            .locator(".role-action-reason");
          await expect(line).toHaveText(said);
          await expect(line).toBeVisible();
          await expect(change).toHaveAccessibleDescription(said);
          await expect(change).not.toHaveAttribute("title");
          await expect(line).not.toHaveAttribute("title");
          const lines = await line.evaluate((element) => {
            const text = document.createRange();
            text.selectNodeContents(element.querySelector("span")!);
            const box = element.getBoundingClientRect();
            const rects = [...text.getClientRects()];
            return {
              count: new Set(rects.map(({ top }) => Math.round(top))).size,
              whole: rects.every(
                (rect) =>
                  rect.left >= box.left &&
                  rect.right <= box.right + 1 &&
                  rect.bottom <= box.bottom + 2,
              ),
            };
          });
          expect(lines.whole).toBe(true);
          if (name === "long") expect(lines.count).toBeGreaterThan(1);
          else expect(lines.count).toBe(1);
          await expect(menu).toBeInViewport({ ratio: 1 });
          const shoot = async (at: string) => {
            await page.evaluate(() =>
              document.fonts.ready.then(() => undefined),
            );
            await shot(page, {
              path: info.outputPath(
                `ade-482-menu-${at}-${language}-${String(width)}.png`,
              ),
              animations: "disabled",
            });
          };
          await shoot(name);

          // In a low window the menu scrolls inside it down to its last item.
          if (width !== 390 || name !== "long") return;
          await page.setViewportSize({ width, height: 280 });
          await expect(menu).toBeInViewport({ ratio: 1 });
          expect(
            await menu.evaluate(
              (element) => element.scrollHeight - element.clientHeight,
            ),
          ).toBeGreaterThan(0);
          const last = menu.getByRole("button").last();
          await last.scrollIntoViewIfNeeded();
          await expect(last).toBeInViewport({ ratio: 1 });
          await shoot("scrolled");
        });
      }
    });
  }
}

// ADE-567: the core's answer that comes while the start is pressed waits for
// the release, so the button stays under the finger and the press starts it.
for (const width of [390, 1440]) {
  test.describe(`a start pressed as the core answers, ${String(width)}px`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 950 } });
    const text = labels.ru;

    const pressStart = async (
      page: Page,
      info: TestInfo,
      form: Locator,
      name: string,
    ) => {
      const frame = async (moment: string) => {
        await shot(page, {
          path: info.outputPath(
            `ade-567-${name}-${moment}-ru-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      };
      const sentence = form.locator(".hooks-question");
      await choose(page, form, text.client, "Codex");
      await holdAnswers(page, "account.model_options");
      await choose(page, form, text.account, text.asking);
      await answerIsLate(page);
      await expect(sentence).toHaveCount(0);
      const moved = await pressThroughAnswer(
        page,
        form.locator('button[type="submit"]'),
        () => frame("pressed"),
      );
      await expect(sentence).toHaveText(text.question);
      await frame("released");
      expect(moved).toBeLessThan(1);
      await expect.poll(() => sentTimes(page, "agent.start")).toBe(1);
    };

    test("a new role", async ({ page }, info) => {
      await addLateAnswers(page);
      await open(page, "ru", `/?project=${teamId}&tab=agents`);
      const panel = page.getByRole("tabpanel", { name: text.agents });
      await panel.getByRole("button", { name: text.add, exact: true }).click();
      const form = panel.getByRole("form", { name: text.add });
      await form.getByRole("textbox").first().fill("Codex");
      await pressStart(page, info, form, "role-form");
    });

    test("the project's agent", async ({ page }, info) => {
      await addLateAnswers(page);
      await open(page, "ru", `/?project=${singleId}`, {
        terminals: [],
        roles: roles.filter((item) => item.id !== agentRole),
      });
      await page
        .locator(".single-agent")
        .getByRole("button", { name: text.openStart, exact: true })
        .click();
      const form = page.locator(".single-agent-start");
      await pressStart(page, info, form, "agent-form");
    });
  });
}
