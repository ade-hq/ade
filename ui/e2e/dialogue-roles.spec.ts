// A team role in «Писать в диалоге»: the start form offers the mode for Claude
// Code only, a restart keeps it, an approval names it, the dialogue signs what a
// role sent, and unread mail does not add a badge to a role or roster.
// Captured in Russian and English at the four widths.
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
  ago,
  controlRequests,
  eachReason,
  keyAccount,
  leadRole,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const labels = {
  ru: {
    locale: "ru-RU",
    lead: "Лид",
    worker: "Разработчик",
    agents: "Агенты",
    projects: "Проекты",
    sections: "Разделы",
    menu: "Меню",
    add: "Добавить роль",
    name: "Название роли",
    newRole: "Ревьюер",
    client: "Программа агента",
    dialogue: /Писать в диалоге/,
    lacks: "Сжатие в простое в этом режиме не работает",
    start: "Запустить",
    refused: "adehq не удалось загрузить или проверить свою копию Claude Code",
    terminal: "Запустить в терминале",
    message: "Сообщение агенту",
    mailTurn: "Уведомление о письме · В работе",
    unread: "Непрочитанные сообщения",
    counted: {
      1: ["1 непрочитанное", "1 непрочитанное сообщение"],
      2: ["2 непрочитанных", "2 непрочитанных сообщения"],
      21: ["21 непрочитанное", "21 непрочитанное сообщение"],
    },
    longWorker: "Разработчик платежей, возвратов и сверки с банком",
    waiting: "Ждёт вас",
    on: "Включено",
    longLead: "Лид команды платежей, возвратов и сверки с банком",
    from: (title: string) => `Сообщение от роли «${title}»`,
    you: "Вы",
    brief: "Сделай экран оплаты картой и приложи скриншоты.",
    asked: "Покажи сначала черновик.",
  },
  en: {
    locale: "en-US",
    lead: "Lead",
    worker: "Developer",
    agents: "Agents",
    projects: "Projects",
    sections: "Sections",
    menu: "Menu",
    add: "Add role",
    name: "Role name",
    newRole: "Reviewer",
    client: "Agent program",
    dialogue: /Write in Dialogue/,
    lacks: "Idle compaction does not work in this mode",
    start: "Start",
    refused: "adehq could not download or verify its copy of Claude Code",
    terminal: "Run in terminal",
    message: "Message to agent",
    mailTurn: "Inbox notice · Running",
    unread: "Unread mail",
    counted: {
      1: ["1 unread", "1 unread message"],
      2: ["2 unread", "2 unread messages"],
      21: ["21 unread", "21 unread messages"],
    },
    longWorker: "Developer of payments, refunds and bank reconciliation",
    waiting: "Waiting for you",
    on: "On",
    longLead: "Lead of payments, refunds and bank reconciliation",
    from: (title: string) => `Message from ${title}`,
    you: "You",
    brief: "Build the card payment screen and attach the screenshots.",
    asked: "Show me a draft first.",
  },
} as const;

type Language = keyof typeof labels;

/** The team of two: a lead that never started and a worker with a tab. */
function team(
  language: Language,
  worker: Partial<Common_Terminal>,
  notes: string[] = [],
  leadMail = false,
  terminalSeat: "worker" | "lead" = "worker",
): Pick<ControlSetup, "roles" | "terminals"> {
  const text = labels[language];
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing Claude tab fixture");
  const tab: Common_Terminal = {
    ...source,
    title: text.worker,
    title_user: text.worker,
    ...worker,
    agent: {
      ...source.agent,
      state: worker.state === "exited" ? "ended" : "waiting_input",
      notes: notes as NonNullable<Common_Terminal["agent"]>["notes"],
      session: {
        ...source.agent.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
  const listed = roles
    .filter((item) => item.project_id === teamId)
    .map((item): Common_AdapterRole => {
      if (item.id === leadRole)
        return {
          ...item,
          title: text.lead,
          ...(leadMail ? { unread_mail: true } : {}),
        };
      if (item.id === workerRole)
        return {
          ...item,
          title: text.worker,
          state: worker.state === "exited" ? "ended" : "waiting_input",
          control: { ...item.control!, set: terminalSeat, launch: null },
        };
      return item;
    });
  return { roles: listed, terminals: [tab] };
}

const stopped: Partial<Common_Terminal> = {
  state: "exited",
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "closed",
    forced: false,
    at: ago(1),
  },
};

/** The accounts of every scene, with the Codex one made the default of its client. */
const withCodexDefault = accounts.map((item) =>
  item.id === keyAccount ? { ...item, is_default: true } : item,
);

async function open(
  page: Page,
  language: Language,
  path: string,
  setup: Partial<ControlSetup>,
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
  await expect(page.locator("html")).toHaveAttribute("lang", language);
}

async function starts(page: Page) {
  return (await controlRequests(page)).filter((item) =>
    item.op.startsWith("agent."),
  );
}

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    const frame = async (
      page: Page,
      info: TestInfo,
      view: string,
      name: string,
    ) => {
      // Only the Projects section has the project rail; another section shows
      // the sections beside it, or their menu button on a tablet.
      const landmark =
        view !== "all-agents"
          ? page.getByRole("navigation", { name: text.projects })
          : width === 1024
            ? page.getByRole("button", { name: text.menu, exact: true })
            : page.getByRole("navigation", { name: text.sections });
      if (width !== 390) await expect(landmark).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-445-${view}-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test.describe(`${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      const openForm = async (
        page: Page,
        launches: ControlSetup["launches"],
      ) => {
        await open(page, language, `/?project=${teamId}&tab=agents`, {
          ...team(language, {}),
          launches,
          // As the core does, the default account of the client answers `account.resolve`:
          // Codex has one here too.
          resolveNoAccount: true,
          accounts: withCodexDefault,
        });
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        const form = panel.getByRole("form", { name: text.add });
        await form.getByRole("textbox", { name: text.name }).fill(text.newRole);
        return { panel, form };
      };

      test("the form starts a Claude role in Dialogue", async ({
        page,
      }, info) => {
        const { panel, form } = await openForm(page, ["started"]);
        const choice = form.getByRole("switch", { name: text.dialogue });
        await expect(choice).not.toBeChecked();
        await expect(form).toContainText(text.lacks);
        await choice.scrollIntoViewIfNeeded();
        await frame(page, info, "form", "off");
        await choice.click();
        await expect(choice).toBeChecked();
        await frame(page, info, "form", "on");
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect(form).toBeHidden();
        await expect(
          panel.getByRole("button", { name: text.newRole, exact: true }),
        ).toBeVisible();
        const [start, ...more] = await starts(page);
        expect(more).toEqual([]);
        expect(start).toMatchObject({
          op: "agent.start",
          args: { client: "claude_code", managed: true },
        });
      });

      test("another client has no such choice", async ({ page }, info) => {
        const { form } = await openForm(page, ["started"]);
        // The choice made for Claude does not travel to the other client.
        await form.getByRole("switch", { name: text.dialogue }).click();
        await form
          .getByRole("combobox", { name: text.client, exact: true })
          .click();
        await page.getByRole("option", { name: "Codex", exact: true }).click();
        await expect(
          form.getByRole("switch", { name: text.dialogue }),
        ).toHaveCount(0);
        await frame(page, info, "form", "other-client");
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect(form).toBeHidden();
        const [start] = await starts(page);
        expect(start?.args.client).toBe("codex");
        expect(start?.args).not.toHaveProperty("managed");
      });

      test("a copy that is not ready offers the terminal", async ({
        page,
      }, info) => {
        const { form } = await openForm(page, [
          "package_unavailable",
          "started",
        ]);
        await form.getByRole("switch", { name: text.dialogue }).click();
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        const notice = page
          .getByRole("alert")
          .filter({ hasText: text.refused });
        await expect(notice).toBeVisible();
        await notice.scrollIntoViewIfNeeded();
        await frame(page, info, "form", "refused");
        await notice
          .getByRole("button", { name: text.terminal, exact: true })
          .click();
        await expect(form).toBeHidden();
        const sent = await starts(page);
        expect(sent.map((item) => item.args.managed)).toEqual([true, false]);
      });

      test("a restart keeps Dialogue", async ({ page }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            ...team(language, stopped, ["managed_dialogue"]),
            launches: ["started"],
            dialogueTurn: null,
          },
        );
        await page
          .locator(".role-tab-header")
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect.poll(() => starts(page)).toHaveLength(1);
        const [restart] = await starts(page);
        expect(restart?.op).toBe("agent.relaunch");
        // The core keeps the mode: the window names none.
        expect(restart?.args).not.toHaveProperty("managed");
        await expect(
          page.getByRole("textbox", { name: text.message }),
        ).toBeEnabled();
        await expect(
          page.locator(".role-tab-header").getByRole("button", {
            name: text.start,
            exact: true,
          }),
        ).toHaveCount(0);
        await frame(page, info, "tab", "restarted");
      });

      test("mail wakes a role in Dialogue", async ({ page }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            ...team(
              language,
              { unread_mail: true },
              ["managed_dialogue"],
              false,
              "lead",
            ),
            dialogueTurn: {
              id: "01a254bc-f780-7010-8010-5eed00000001",
              state: "running",
              mail: true,
            },
          },
        );
        await expect(page.getByText(text.mailTurn)).toBeVisible();
        await expect(page.locator(".role-tab-header")).toBeVisible();
        await expect(
          page.locator(".role-tab-header .unread-mail-mark"),
        ).toHaveCount(0);
        await frame(page, info, "tab", "mail-wakes");
      });

      test("the dialogue signs what the lead sent", async ({ page }, info) => {
        // A long name shows how the signature wraps on a phone.
        const title = width === 390 ? text.longLead : text.lead;
        const from = { kind: "role", title } as const;
        const line = (offset: number, words: string) =>
          ({
            kind: "message",
            offset,
            n: 0,
            at: ago(3),
            role: "user",
            text: words,
            truncated: false,
          }) as const;
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            ...team(language, {}, ["managed_dialogue"]),
            dialogueTurn: null,
            dialogueItems: [
              { ...line(0, text.brief), from },
              line(300, text.asked),
              {
                ...line(
                  600,
                  "ADE inbox notice: You have unread role mail. Read it with `ade mail inbox`.",
                ),
                from,
              },
            ],
          },
        );
        const log = page.locator(".role-view-dialogue").getByRole("log");
        await expect(
          log.getByRole("article", { name: text.from(title), exact: true }),
        ).toHaveCount(2);
        const own = log.getByRole("article", { name: text.you, exact: true });
        await expect(own).toHaveCount(1);
        await expect(own).toContainText(text.asked);
        await frame(page, info, "tab", "signed");
      });

      test("an approval says the role opens in Dialogue", async ({
        page,
      }, info) => {
        const approval = eachReason().standing_role;
        approval.subject.terms.managed = true;
        await open(page, language, `/?project=${teamId}`, {
          ...team(language, {}),
          approvals: [approval],
        });
        const item = page
          .getByRole("region", { name: text.waiting })
          .locator(`[data-approval="${approval.id}"]`);
        await item.locator(".approval-row").click();
        const fact = item
          .locator(".approval-facts > div")
          .filter({ hasText: text.dialogue });
        await expect(fact.locator("dd")).toHaveText(text.on);
        await item.scrollIntoViewIfNeeded();
        await frame(page, info, "approval", "dialogue");
      });

      test("roles that nothing wakes have no mail badge", async ({
        page,
      }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          team(language, { ...stopped, unread_mail: true }, [], true, "lead"),
        );
        await expect(page.locator(".role-tab-header")).toBeVisible();
        await expect(
          page.locator(".role-tab-header .unread-mail-mark"),
        ).toHaveCount(0);
        await frame(page, info, "tab", "mail-stopped");

        await page.goto(`/?project=${teamId}&tab=agents`);
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await expect(
          panel.locator('[data-state="never_started"]'),
        ).toBeVisible();
        await expect(panel.locator(".unread-mail-mark")).toHaveCount(0);
        await frame(page, info, "agents", "mail-unwakeable");

        await page.goto("/?section=agents");
        await expect(
          page.locator('.agent-row[data-role="' + workerRole + '"]'),
        ).toBeVisible();
        await expect(
          page.locator('.agent-row[data-role="' + leadRole + '"]'),
        ).toBeVisible();
        await expect(page.locator(".unread-mail-mark")).toHaveCount(0);
        await frame(page, info, "all-agents", "mail-unwakeable");
      });
    });
  }
}

// Keep the counted and older-core payloads that used to render the badge.
const otherTerminal = "01a254bc-f780-7002-8002-5eed00000453";

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1440]) {
    test.describe(`unread mail in ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      for (const count of [1, 2, 21, undefined] as const) {
        const name = count ? text.counted[count][1] : text.unread;
        test(`${String(count ?? "no number")}: role names fit without a badge`, async ({
          page,
        }, info) => {
          const mail = { unread_mail: true, unread_mail_count: count };
          const setup = team(
            language,
            {
              ...stopped,
              ...mail,
              title: text.longWorker,
              title_user: text.longWorker,
            },
            [],
            false,
            "lead",
          );
          const { agent: _agent, ...plain } = setup.terminals![0]!;
          const other: Common_Terminal = {
            ...plain,
            id: otherTerminal,
            title: "fish",
            title_user: null,
            shell: { program: "/usr/bin/fish", args: [] },
            accounts: [],
            unread_mail: undefined,
            unread_mail_count: undefined,
          };
          const roles = setup.roles!.map((item) =>
            item.id === leadRole
              ? { ...item, ...mail, title: text.longLead }
              : item,
          );
          await open(
            page,
            language,
            `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
            { roles, terminals: [...setup.terminals!, other] },
          );
          const frame = async (view: string) => {
            await page.evaluate(() => document.fonts.ready);
            expect(
              await page.evaluate(() => document.documentElement.scrollWidth),
            ).toBeLessThanOrEqual(width);
            await shot(page, {
              path: info.outputPath(
                `ade-453-4-${view}-${String(count ?? "no-number")}-${language}-${String(width)}.png`,
              ),
              animations: "disabled",
            });
          };
          const whole = async (row: Locator, title: Locator) => {
            await expect(row.locator(".unread-mail-mark")).toHaveCount(0);
            await expect(
              row.getByRole("img", { name, exact: true }),
            ).toHaveCount(0);
            await expect(title).toBeVisible();
            const within = await title.evaluate((element) => {
              const box = element
                .closest(".terminal-tab, .agent-row")!
                .getBoundingClientRect();
              const { left, right } = element.getBoundingClientRect();
              return left >= box.left - 1 && right <= box.right + 1;
            });
            expect(within).toBe(true);
            expect((await title.boundingBox())!.width).toBeGreaterThan(72);
          };

          const header = page.locator(".role-tab-header");
          await expect(header).toBeVisible();
          await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
          await expect(
            header.getByRole("img", { name, exact: true }),
          ).toHaveCount(0);
          await frame("header");

          await page.goto(
            `/?project=${teamId}&tab=terminals&terminal=${otherTerminal}`,
          );
          const tab = page.locator(
            `.terminal-tab[data-terminal="${workerTerminal}"]`,
          );
          await expect(tab).toHaveAttribute("aria-selected", "false");
          await whole(tab, tab.locator(".terminal-tab-name"));
          await frame("tab");

          await page.goto(`/?project=${teamId}&tab=agents`);
          const panel = page.getByRole("tabpanel", { name: text.agents });
          const rows = panel.locator(
            '.agent-row[data-role-key="lead"], .agent-row[data-role-key="dev-2"]',
          );
          await expect(rows).toHaveCount(2);
          for (const row of await rows.all())
            await whole(row, row.locator(".agent-row-name"));
          if (width === 390)
            // A phone has the room below: the long name is not cut.
            expect(
              await rows
                .locator(".agent-row-name-text")
                .evaluateAll(
                  (names) =>
                    names.filter(
                      (item) => item.scrollWidth > item.clientWidth + 1,
                    ).length,
                ),
            ).toBe(0);
          await frame("agents");

          await page.goto("/?section=agents");
          const all = page.locator(
            '.agent-row[data-role="' +
              leadRole +
              '"], .agent-row[data-role="' +
              workerRole +
              '"]',
          );
          await expect(all).toHaveCount(2);
          for (const row of await all.all())
            await whole(row, row.locator(".agent-row-name"));
          await frame("all-agents");
        });
      }
    });
  }
}
