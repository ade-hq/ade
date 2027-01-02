// ADE-843. A role's set and its key can differ. Check what the person sees
// and the request sent to the control bridge, including the set implied by a key.
import { expect, test, type Page } from "@playwright/test";
import { introductions } from "../src/i18n/introductions/en";
import {
  addControlCore,
  ahead,
  controlRequests,
  leadRole,
  roles,
  singleId,
  teamId,
  terminals,
  mainAccount,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  refuseFromLoad,
  refuseNoMore,
  releaseAnswers,
} from "./support/late-answer";

test.use({ viewport: { width: 390, height: 844 }, locale: "ru-RU" });
const notice = "В команде нет ПМ";
const warning = "Команда останется без ПМ.";
const pmHint = "Ведёт проект: запускает, останавливает и убирает любые роли";
const leadHint = "Раздаёт работу исполнителям и проверяет её";
const pm = roles.map((role) =>
  role.id === workerRole
    ? { ...role, control: { ...role.control!, set: "pm" as const } }
    : role,
);
const noLead = pm.filter((role) => role.id !== leadRole);

async function open(
  page: Page,
  setup: Partial<ControlSetup> = {},
  path = "&tab=agents",
  project = teamId,
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    launches: ["started"],
    // As the core does: the client's default account answers `account.resolve`.
    resolveNoAccount: true,
    ...setup,
  });
  await page.goto(`/?project=${project}${path}`);
}

function fields(page: Page) {
  const form = page.getByRole("form", { name: "Добавить роль" });
  const who = form.getByRole("combobox", {
    name: "Кто это в команде",
    exact: true,
  });
  return {
    form,
    who,
    name: form.getByRole("textbox", { name: "Название роли" }),
    task: form.getByLabel("Первое задание", { exact: true }),
    area: (name: string) => form.getByRole("radio", { name, exact: true }),
    start: form.getByRole("button", { name: "Запустить", exact: true }),
    choose: async (name: string) => {
      await who.click();
      await form.getByRole("option", { name, exact: true }).click();
    },
  };
}

async function add(page: Page) {
  await page
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  return fields(page);
}

const addPm = (page: Page) =>
  page.getByRole("button", { name: "Добавить ПМ", exact: true });

async function start(page: Page) {
  const role = fields(page);
  await role.start.click();
  await expect(role.form).toBeHidden();
  const sent = (await controlRequests(page)).filter(
    ({ op }) => op === "agent.start",
  );
  expect(sent).toHaveLength(1);
  return sent[0]!.args;
}

test(
  "PM comes first, fills an empty name and sends the PM task under pm",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page);
    const role = await add(page);
    await expect(role.who).toHaveText("Worker");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "PM",
      "Lead",
      "Worker",
      "Reviewer",
    ]);
    await role.form.getByRole("option", { name: "PM", exact: true }).click();
    await expect(role.name).toHaveValue("PM");
    await expect(role.who).toHaveAccessibleDescription(pmHint);
    await expect(role.task).toHaveValue(introductions.pm);
    expect(await start(page)).toEqual({
      project_id: teamId,
      role: { key: "pm", title: "PM" },
      client: "claude_code",
      cwd: { kind: "project" },
      prompt: introductions.pm,
      expect_account_id: mainAccount,
    });
  },
);

test(
  "Development chooses the missing lead, with the lead task and key",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, { roles: noLead });
    const role = await add(page);
    await role.area("Разработка").check();
    await expect(role.who).toHaveText("Lead");
    await expect(role.who).toHaveAccessibleDescription(leadHint);
    await expect(role.task).toHaveValue(introductions.lead);
    expect(await start(page)).toEqual({
      project_id: teamId,
      role: { key: "lead", title: "Development" },
      client: "claude_code",
      cwd: { kind: "project" },
      prompt: introductions.lead,
      expect_account_id: mainAccount,
    });
  },
);

test(
  "a PM by set hides the choice and a second lead needs explicit rights",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, { roles: pm });
    const role = await add(page);
    await role.area("Разработка").check();
    await expect(role.who).toHaveText("Worker");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "Lead",
      "Worker",
      "Reviewer",
    ]);
    await role.form.getByRole("option", { name: "Lead", exact: true }).click();
    expect(await start(page)).toMatchObject({
      role: { key: expect.stringMatching(/^role-development-/) },
      control: { set: "lead" },
      prompt: introductions.lead,
    });
  },
);

test(
  "a manual choice and a changed task survive an area change and reload",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, { roles: noLead });
    const role = await add(page);
    await role.choose("Reviewer");
    await role.task.fill("Проверь отчёт");
    await role.area("Разработка").check();
    await page.reload();
    await expect(role.who).toHaveText("Reviewer");
    await expect(role.task).toHaveValue("Проверь отчёт");
    expect(await start(page)).toMatchObject({
      role: { key: expect.stringMatching(/^role-development-/) },
      control: { set: "reviewer" },
      prompt: "Проверь отчёт",
    });
  },
);

test(
  "a saved form without a kind opens with the area default and its own task",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.addInitScript((id) => {
      sessionStorage.setItem(
        `ade.startForms.v1.${id}`,
        JSON.stringify({
          role: {
            opened: true,
            area: "development",
            name: "Команда",
            task: "Проверь проект",
          },
        }),
      );
    }, teamId);
    await open(page, { roles: noLead });
    const role = fields(page);
    await expect(role.name).toHaveValue("Команда");
    await expect(role.who).toHaveText("Lead");
    await expect(role.task).toHaveValue("Проверь проект");
  },
);

for (const [screen, path] of [
  ["Overview", ""],
  ["Agents", "&tab=agents"],
] as const) {
  test(
    `${screen} offers a named, editable PM with the PM task`,
    { tag: "@chromium" },
    async ({ page }) => {
      await open(page, {}, path);
      const panel = page.getByRole("tabpanel", {
        name: screen === "Overview" ? "Обзор" : "Агенты",
        exact: true,
      });
      await expect(panel.getByText(notice, { exact: true })).toBeVisible();
      await addPm(page).click();
      const role = fields(page);
      await expect(role.area("Другая")).toBeChecked();
      await expect(role.name).toHaveValue("PM");
      await expect(role.who).toHaveText("PM");
      await expect(role.task).toHaveValue(introductions.pm);
      await role.name.fill("Руководитель");
      await role.area("Дизайн").check();
      await expect(role.name).toHaveValue("Руководитель");
      await expect(role.who).toHaveText("PM");
    },
  );
}

test(
  "the notice waits for the roles and disappears for a PM with another key",
  { tag: "@chromium" },
  async ({ page }) => {
    await addLateAnswers(page, "role.list");
    await open(page, { roles: pm });
    await answerIsLate(page);
    await expect(
      page.getByRole("button", { name: "Добавить роль", exact: true }),
    ).toBeVisible();
    await expect(addPm(page)).toHaveCount(0);
    await releaseAnswers(page);
    await expect(page.locator(`[data-role-key="lead"]`)).toBeVisible();
    await expect(addPm(page)).toHaveCount(0);
    await expect(page.getByText(notice, { exact: true })).toHaveCount(0);
  },
);

test(
  "the role and first task wait for the team and retry a refused read",
  { tag: "@chromium" },
  async ({ page }) => {
    await addLateAnswers(page, "role.list");
    await refuseFromLoad(page, ["role.list"]);
    await open(page, { roles: pm });
    await answerIsLate(page);
    const role = await add(page);
    await role.area("Разработка").click();
    await expect(role.who).toBeDisabled();
    await expect(role.who).toHaveText("");
    await expect(role.who).toHaveAccessibleDescription("Читаем роли проекта…");
    await expect(role.task).toHaveValue("");
    await expect(role.start).toBeDisabled();
    await role.task.fill("Задача до ответа");
    await releaseAnswers(page);
    await expect(role.who).toHaveAccessibleDescription("Роли не загрузились.");
    await expect(role.who).toBeDisabled();
    await refuseNoMore(page, "role.list");
    await role.form
      .getByRole("button", { name: "Повторить", exact: true })
      .click();
    await expect(role.who).toBeEnabled();
    await expect(role.who).toHaveText("Worker");
    await expect(role.task).toHaveValue("Задача до ответа");
    await role.who.click();
    await expect(
      role.form.getByRole("option", { name: "PM", exact: true }),
    ).toHaveCount(0);
  },
);

test(
  "a team without control offers neither a PM nor a set",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, { available: false });
    await expect(page.locator('[data-role-key="lead"]')).toBeVisible();
    await expect(addPm(page)).toHaveCount(0);
    const role = await add(page);
    await expect(role.who).toHaveCount(0);
    await expect(role.task).toHaveValue("");
  },
);

test(
  "a single agent has no PM notice",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, {}, "", singleId);
    await expect(
      page.getByRole("region", { name: "Агент проекта" }),
    ).toBeVisible();
    await expect(addPm(page)).toHaveCount(0);
    await expect(page.getByText(notice, { exact: true })).toHaveCount(0);
  },
);

test(
  "the waiting row asks before removing the only PM",
  { tag: "@webkit" },
  async ({ page }) => {
    const waiting = roles.map((role) =>
      role.id === leadRole
        ? {
            ...role,
            key: "pm",
            title: "ПМ",
            control: { ...role.control!, set: "pm" as const },
          }
        : role,
    );
    await open(page, { roles: waiting });
    await page.getByRole("button", { name: "Убрать роль «ПМ»" }).click();
    const question = page.locator(".roster-item .core-confirm");
    await expect(question).toContainText(warning);
    await expect(
      question.getByRole("button", { name: "Убрать", exact: true }),
    ).toBeFocused();
    await question.getByRole("button", { name: "Отмена" }).click();
    await expect(question).toHaveCount(0);
    await expect(page.locator('[data-role-key="pm"]')).toBeVisible();
  },
);

test(
  "the tab warns only for the last PM, by set",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(
      page,
      { roles: pm },
      `&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await header
      .getByRole("button", { name: "Удалить роль", exact: true })
      .click();
    await expect(header.locator(".role-tab-remove")).toContainText(warning);
    await expect(
      header.locator(".role-tab-remove button").first(),
    ).toBeFocused();
  },
);

test(
  "a fresh role from the global roster uses the project's PM and lead",
  { tag: "@chromium" },
  async ({ page }) => {
    const plain = {
      ...terminals[0]!,
      id: "01a254bc-f780-7002-8002-5eed00000843",
      position: 1,
      agent: undefined,
      accounts: undefined,
      shell: { program: "/bin/bash", args: [] },
      title: "Claude Code",
      title_user: null,
      title_program: "Claude Code",
      hand_session: { client: "claude_code" as const, account_id: mainAccount },
    };
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      roles: pm,
      terminals: [...terminals, plain],
      launches: ["started"],
    });
    await page.goto("/?section=agents");
    const row = page.locator(
      `.global-roster-standalone-row[data-terminal="${plain.id}"]`,
    );
    await row
      .getByRole("button", { name: "Сделать ролью", exact: true })
      .click();
    await row
      .getByRole("button", { name: "Запустить новую роль", exact: true })
      .click();
    const role = fields(page);
    await role.area("Разработка").check();
    await expect(role.who).toHaveText("Worker");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "Lead",
      "Worker",
      "Reviewer",
    ]);
    await role.form
      .getByRole("option", { name: "Reviewer", exact: true })
      .click();
    expect(await start(page)).toMatchObject({
      control: { set: "reviewer" },
      prompt: introductions.reviewer,
    });
  },
);

test(
  "a PM that never ran gives its fixed key to the next press",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, { launches: ["spawn_failed", "started"] });
    await addPm(page).click();
    const role = fields(page);
    await role.start.click();
    await expect(
      role.form.locator("..").locator(".core-role-refusal"),
    ).toBeVisible();
    await expect(role.who).toHaveText("PM");
    await role.name.fill("Другой ПМ");
    await role.start.click();
    await expect(role.form).toBeHidden();
    const sent = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.start" || op === "role.remove",
    );
    expect(sent.map(({ op }) => op)).toEqual([
      "agent.start",
      "role.remove",
      "agent.start",
    ]);
    expect(sent[2]!.args).not.toHaveProperty("control");
    expect(sent[2]!.args).toMatchObject({
      role: { key: "pm", title: "Другой ПМ" },
      prompt: introductions.pm,
    });
  },
);

async function refusedStart(page: Page, development: boolean) {
  await open(page, {
    roles: development ? noLead : roles,
    launches: [{ held: ahead(20), account: mainAccount }, "started"],
  });
  const role = await add(page);
  if (development) await role.area("Разработка").check();
  else await role.name.fill("Команда");
  await role.start.click();
  await expect(
    role.form.locator("..").locator(".core-role-refusal"),
  ).toBeVisible();
  await role.choose(development ? "Worker" : "PM");
  await role.start.click();
  await expect(role.form).toBeHidden();
  const sent = (await controlRequests(page)).filter(
    ({ op }) => op === "agent.start" || op === "role.remove",
  );
  expect(sent.map(({ op }) => op)).toEqual(["agent.start", "agent.start"]);
  return sent.map(({ args }) => args);
}

test(
  "a refused lead gives up its key when the person starts a worker",
  { tag: "@chromium" },
  async ({ page }) => {
    const [first, second] = await refusedStart(page, true);
    expect(first).toMatchObject({ role: { key: "lead" } });
    expect(second).toMatchObject({
      role: { key: expect.stringMatching(/^role-development-/) },
      prompt: introductions.worker,
    });
    expect(second).not.toHaveProperty("control");
  },
);

test(
  "a refused worker gives up its key when the person starts a PM",
  { tag: "@chromium" },
  async ({ page }) => {
    const [first, second] = await refusedStart(page, false);
    expect(first).toMatchObject({
      role: { key: expect.stringMatching(/^role-other-/) },
    });
    expect(second).toMatchObject({
      role: { key: "pm" },
      prompt: introductions.pm,
    });
    expect(second).not.toHaveProperty("control");
  },
);
