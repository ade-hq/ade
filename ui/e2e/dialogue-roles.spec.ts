// A team role in «Писать в диалоге»: the start form offers the mode for Claude
// Code only, a restart keeps it, and unread mail shows on every role, the ones
// that nothing can wake included. Captured in Russian and English at the four
// widths.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  controlRequests,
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
    add: "Добавить роль",
    name: "Название роли",
    newRole: "Ревьюер",
    client: "Клиент",
    dialogue: /Писать в диалоге/,
    lacks: "сжатие в простое работает только в обычном терминале",
    start: "Запустить",
    refused: "adehq не удалось загрузить или проверить свою копию Claude Code",
    terminal: "Запустить в терминале",
    message: "Сообщение агенту",
    mailTurn: "Уведомление о письме · В работе",
    unread: "Непрочитанные сообщения",
  },
  en: {
    locale: "en-US",
    lead: "Lead",
    worker: "Developer",
    agents: "Agents",
    projects: "Projects",
    add: "Add role",
    name: "Role name",
    newRole: "Reviewer",
    client: "Client",
    dialogue: /Write in Dialogue/,
    lacks: "idle compaction works only in an ordinary terminal",
    start: "Start",
    refused: "adehq could not download or verify its copy of Claude Code",
    terminal: "Run in terminal",
    message: "Message to agent",
    mailTurn: "Inbox notice · Running",
    unread: "Unread mail",
  },
} as const;

type Language = keyof typeof labels;

/** The team of two: a lead that never started and a worker with a tab. */
function team(
  language: Language,
  worker: Partial<Common_Terminal>,
  notes: string[] = [],
  leadMail = false,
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
          control: { ...item.control!, launch: null },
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
      if (width !== 390)
        await expect(
          page.getByRole("navigation", { name: text.projects }),
        ).toBeVisible();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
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
            ...team(language, { unread_mail: true }, ["managed_dialogue"]),
            dialogueTurn: {
              id: "01a254bc-f780-7010-8010-5eed00000001",
              state: "running",
              mail: true,
            },
          },
        );
        await expect(page.getByText(text.mailTurn)).toBeVisible();
        await expect(
          page
            .locator(".role-tab-header")
            .getByRole("img", { name: text.unread }),
        ).toBeVisible();
        await frame(page, info, "tab", "mail-wakes");
      });

      test("mail shows on roles that nothing wakes", async ({ page }, info) => {
        await open(
          page,
          language,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          team(language, { ...stopped, unread_mail: true }, [], true),
        );
        await expect(
          page
            .locator(".role-tab-header")
            .getByRole("img", { name: text.unread }),
        ).toBeVisible();
        await frame(page, info, "tab", "mail-stopped");

        await page.goto(`/?project=${teamId}&tab=agents`);
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await expect(
          panel
            .locator('[data-state="never_started"]')
            .getByRole("img", { name: text.unread }),
        ).toBeVisible();
        await expect(panel.getByRole("img", { name: text.unread })).toHaveCount(
          2,
        );
        await frame(page, info, "agents", "mail-unwakeable");

        await page.goto("/?section=agents");
        await expect(page.getByRole("img", { name: text.unread })).toHaveCount(
          2,
        );
        await frame(page, info, "all-agents", "mail-unwakeable");
      });
    });
  }
}
