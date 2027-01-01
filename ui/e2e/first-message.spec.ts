// ADE-628 (projects.md 1.1): a role that the person adds with «Добавить роль»
// starts with the wizard's introduction, seen and changed in the form. What is
// in the field goes out as `prompt` of `agent.start`, and an emptied field
// sends none. Captured filled and emptied.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { introductions as english } from "../src/i18n/introductions/en";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import {
  addControlCore,
  agentRole,
  agentTerminal,
  controlRequests,
  mainAccount,
  roles,
  singleId,
  teamId,
  terminals,
  type ControlSetup,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { addLateAnswers, answerWith } from "./support/late-answer";

const labels = {
  ru: {
    locale: "ru-RU",
    introductions: english,
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    role: "Верстальщик",
    task: "Первое задание",
    introduction: "Кто это в команде",
    worker: "Worker",
    reviewer: "Reviewer",
    start: "Запустить",
    answers:
      "Агент прочитает первое задание при запуске и потратит лимит аккаунта на ответ. Текст можно изменить или очистить.",
    waits: "Агент запустится без сообщения и будет ждать, пока вы напишете.",
  },
  en: {
    locale: "en-US",
    introductions: english,
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    role: "Layout",
    task: "First assignment",
    introduction: "Who this is in the team",
    worker: "Worker",
    reviewer: "Reviewer",
    start: "Start",
    answers:
      "The agent reads this first task at startup and uses the account's limit to answer. You can edit or clear it.",
    waits: "The agent starts without a message and waits for you to write.",
  },
} as const;

type Language = keyof typeof labels;

async function open(
  page: Page,
  language: Language,
  path: string,
  setup: Partial<ControlSetup>,
) {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    launches: ["started"],
    ...setup,
  });
  await page.goto(path);
}

const starts = async (page: Page) =>
  (await controlRequests(page))
    .filter((item) => item.op === "agent.start")
    .map((item) => item.args);

/** The open form of a new role, named, with the fields of its first message. */
async function newRole(
  page: Page,
  language: Language,
  setup: Partial<ControlSetup> = {},
) {
  const text = labels[language];
  await open(page, language, `/?project=${teamId}&tab=agents`, {
    // As the core does: the client's default account answers `account.resolve`.
    resolveNoAccount: true,
    ...setup,
  });
  const panel = page.getByRole("tabpanel", { name: text.agents });
  await panel.getByRole("button", { name: text.add, exact: true }).click();
  const form = panel.getByRole("form", { name: text.add });
  await form.getByRole("textbox", { name: text.name }).fill(text.role);
  const kind = form.getByRole("combobox", {
    name: text.introduction,
    exact: true,
  });
  return {
    text,
    form,
    kind,
    task: form.getByLabel(text.task, { exact: true }),
    async choose(name: string) {
      await kind.click();
      await form.getByRole("option", { name, exact: true }).click();
      await expect(kind).toHaveText(name);
    },
    /** Starts the role and gives the one request that went out. */
    async start() {
      await form.getByRole("button", { name: text.start, exact: true }).click();
      await expect(form).toBeHidden();
      const [start, ...others] = await starts(page);
      expect(others).toEqual([]);
      return start;
    },
  };
}

/** The whole request of a new role on Claude Code, with a prompt or without one. */
const request = (language: Language, prompt?: string) => ({
  project_id: teamId,
  role: {
    key: expect.stringMatching(/^role-other-/),
    title: labels[language].role,
  },
  client: "claude_code",
  cwd: { kind: "project" },
  ...(prompt === undefined ? {} : { prompt }),
});

/** The same from the form of a new role, which names the account of the launch order. */
const formRequest = (language: Language, prompt?: string) => ({
  ...request(language, prompt),
  expect_account_id: mainAccount,
});

for (const [language, widths] of [
  ["ru", [390, 1024, 1200, 1440]],
  ["en", [390]],
] as const)
  for (const width of widths)
    test.describe(`the first message of a new role, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: labels[language].locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      /** The field stands whole in the picture, as wide as the form's rows. */
      const frame = async (
        page: Page,
        info: TestInfo,
        { form, task }: Awaited<ReturnType<typeof newRole>>,
        hint: string,
        name: string,
      ) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await task.evaluate((field) =>
          field.scrollIntoView({ block: "center", behavior: "instant" }),
        );
        await expect(task).toBeInViewport({ ratio: 1 });
        await expect(form.getByText(hint, { exact: true })).toBeInViewport({
          ratio: 1,
        });
        const [field, row] = await Promise.all(
          [task, form.locator(".worktree-sandbox-row")].map((part) =>
            part.boundingBox(),
          ),
        );
        expect(Math.abs(field!.x - row!.x)).toBeLessThanOrEqual(1);
        expect(Math.abs(field!.width - row!.width)).toBeLessThanOrEqual(1);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(
            `ade-628-${name}-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      };

      test("the worker's text stands in the form and goes out with the start", async ({
        page,
      }, info) => {
        const role = await newRole(page, language);
        const { text, kind, task } = role;
        await expect(kind).toHaveText(text.worker);
        await expect(task).toHaveValue(text.introductions.worker);
        await expect(task).toHaveAccessibleDescription(text.answers);
        await frame(page, info, role, text.answers, "filled");
        expect(await role.start()).toEqual(
          formRequest(language, text.introductions.worker),
        );
      });

      test("an emptied field sends no message", async ({ page }, info) => {
        const role = await newRole(page, language);
        const { text, task } = role;
        await task.fill("");
        await expect(task).toHaveAccessibleDescription(text.waits);
        await frame(page, info, role, text.waits, "emptied");
        expect(await role.start()).toEqual(formRequest(language));
      });
    });

test.describe("the rules of the first message", () => {
  test.use({ locale: "ru-RU", viewport: { width: 1440, height: 950 } });
  const text = labels.ru;
  const own = "Проверь вход по ссылке и напиши лиду";

  test(
    "the reviewer's text goes out when the person picks it",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const role = await newRole(page, "ru");
      await role.choose(text.reviewer);
      await expect(role.task).toHaveValue(english.reviewer);
      await role.choose(text.worker);
      await expect(role.task).toHaveValue(english.worker);
      await role.choose(text.reviewer);
      await expect(role.task).toHaveValue(english.reviewer);
      expect(await role.start()).toEqual({
        ...formRequest("ru", english.reviewer),
        control: { set: "reviewer" },
      });
    },
  );

  test(
    "another pick leaves the person's own text",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const role = await newRole(page, "ru");
      await role.task.fill(`${own}\n`);
      await role.choose(text.reviewer);
      await expect(role.task).toHaveValue(`${own}\n`);
      await expect(role.task).toHaveAccessibleDescription(text.answers);
      expect(await role.start()).toEqual({
        ...formRequest("ru", own),
        control: { set: "reviewer" },
      });
    },
  );

  test(
    "another pick does not fill an emptied field again",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const role = await newRole(page, "ru");
      await role.task.fill("");
      await role.choose(text.reviewer);
      await expect(role.task).toHaveValue("");
      await expect(role.task).toHaveAccessibleDescription(text.waits);
      expect(await role.start()).toEqual({
        ...formRequest("ru"),
        control: { set: "reviewer" },
      });
    },
  );

  // control.md 3.3: such a core refuses every `ade` command, so there is no
  // introduction to choose.
  for (const typed of [undefined, own])
    test(
      `without role control the field starts empty, ${typed ? "and a typed text goes" : "and nothing goes"}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const role = await newRole(page, "ru", { available: false });
        await expect(role.task).toHaveValue("");
        await expect(role.task).toHaveAccessibleDescription(text.waits);
        await expect(role.kind).toHaveCount(0);
        if (typed) {
          await role.task.fill(typed);
          await expect(role.task).toHaveAccessibleDescription(text.answers);
        }
        expect(await role.start()).toEqual(formRequest("ru", typed));
      },
    );

  test(
    "a start that goes on in the terminal brings the message too",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const { form, task } = await newRole(page, "ru", {
        launches: ["package_unavailable", "started"],
      });
      await task.fill(own);
      await form.getByRole("switch", { name: /Писать в диалоге/ }).click();
      await form.getByRole("button", { name: text.start, exact: true }).click();
      await page
        .getByRole("alert")
        .getByRole("button", { name: "Запустить в терминале", exact: true })
        .click();
      await expect(form).toBeHidden();
      expect(await starts(page)).toEqual([
        { ...formRequest("ru", own), managed: true },
        { ...formRequest("ru", own), managed: false },
      ]);
    },
  );

  test(
    "a form that goes on with a session has no first message",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const plain: Common_Terminal = {
        ...terminals[0]!,
        id: "01a254bc-f780-7002-8002-5eed00000628",
        generation: 3,
        position: 1,
        agent: undefined,
        accounts: undefined,
        shell: { program: "/bin/bash", args: [] },
        title: "Claude Code",
        title_user: null,
        title_program: "Claude Code",
        hand_session: { client: "claude_code", account_id: mainAccount },
      };
      const tabs = [...terminals, plain];
      const session = "0898aad5-7913-4fc5-b400-808fd31bff1b";
      await addLateAnswers(page);
      await open(page, "ru", `/?project=${teamId}&tab=agents`, {
        terminals: tabs,
      });
      const panel = page.getByRole("tabpanel", { name: text.agents });
      const adopt = panel
        .locator(".roster-standalone")
        .getByRole("button", { name: "Сделать ролью", exact: true });
      await expect(adopt).toBeEnabled();
      await answerWith(page, "terminal.list", {
        terminals: tabs,
        adoption: {
          account_id: mainAccount,
          client: "claude_code",
          session_id: session,
        },
      });
      await adopt.click();
      const form = panel.getByRole("form", { name: "Сделать ролью" });
      await form.getByRole("textbox", { name: text.name }).fill(text.role);
      await expect(form.getByLabel(text.task, { exact: true })).toHaveCount(0);
      await expect(
        form.getByRole("combobox", { name: text.introduction, exact: true }),
      ).toHaveCount(0);
      await form.getByRole("checkbox").check();
      await form
        .getByRole("button", { name: "Продолжить в роли", exact: true })
        .click();
      await expect(form).toBeHidden();
      const { cwd: _cwd, ...resumed } = request("ru");
      expect(await starts(page)).toEqual([
        {
          ...resumed,
          resume_from_session: {
            terminal_id: plain.id,
            expect_generation: plain.generation,
            session_id: session,
            confirm_stop: true,
          },
        },
      ]);
    },
  );

  test(
    "the project's single agent has no first message",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await open(page, "ru", `/?project=${singleId}`, {
        terminals: terminals.filter(({ id }) => id !== agentTerminal),
        roles: roles.filter(({ id }) => id !== agentRole),
      });
      await page
        .getByRole("button", { name: "Запустить агента", exact: true })
        .click();
      const form = page.locator(".single-agent-start:visible");
      const start = form.getByRole("button", {
        name: "Запустить Claude Code",
        exact: true,
      });
      await expect(start).toBeEnabled();
      await expect(form.getByLabel(text.task, { exact: true })).toHaveCount(0);
      await start.click();
      await expect.poll(() => starts(page)).toHaveLength(1);
      const [sent] = await starts(page);
      expect(sent).toMatchObject({ role: { key: "agent" } });
      expect(sent).not.toHaveProperty("prompt");
    },
  );
});
