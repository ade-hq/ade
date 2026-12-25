// ADE-843. A role's set and its key can differ. Check what the person sees
// and the request sent to the control bridge, which does not assign sets.
import { expect, test, type Page, type Locator } from "@playwright/test";
import { shot } from "./support/core-build";
import { introductions } from "../src/i18n/introductions/ru";
import {
  addControlCore,
  ahead,
  ago,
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
  releaseAnswers,
} from "./support/late-answer";

test.use({ viewport: { width: 390, height: 844 }, locale: "ru-RU" });
const notice = "В команде нет ПМ";
const warning = "Команда останется без ПМ.";
const pmHint = "Ведёт проект: запускает, останавливает и убирает любые роли";
const leadHint = "Запускает исполнителей и ревьюеров своей команды";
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
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    launches: ["started"],
    ...setup,
  });
  await page.goto(`/?project=${teamId}${path}`);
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
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
  async ({ page }) => {
    await open(page);
    const role = await add(page);
    await expect(role.who).toHaveText("Исполнитель");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "ПМ",
      "Лид",
      "Исполнитель",
      "Ревьюер",
    ]);
    await role.form.getByRole("option", { name: "ПМ", exact: true }).click();
    await expect(role.name).toHaveValue("ПМ");
    await expect(role.who).toHaveAccessibleDescription(pmHint);
    await expect(role.task).toHaveValue(introductions.pm);
    expect(await start(page)).toEqual({
      project_id: teamId,
      role: { key: "pm", title: "ПМ" },
      client: "claude_code",
      cwd: { kind: "project" },
      prompt: introductions.pm,
    });
  },
);

test(
  "Development chooses the missing lead, with the lead task and key",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
  async ({ page }) => {
    await open(page, { roles: noLead });
    const role = await add(page);
    await role.area("Разработка").check();
    await expect(role.who).toHaveText("Лид");
    await expect(role.who).toHaveAccessibleDescription(leadHint);
    await expect(role.task).toHaveValue(introductions.lead);
    expect(await start(page)).toEqual({
      project_id: teamId,
      role: { key: "lead", title: "Разработка" },
      client: "claude_code",
      cwd: { kind: "project" },
      prompt: introductions.lead,
    });
  },
);

test(
  "a PM by set hides the choice and a second lead needs explicit rights",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
  async ({ page }) => {
    await open(page, { roles: pm });
    const role = await add(page);
    await role.area("Разработка").check();
    await expect(role.who).toHaveText("Исполнитель");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "Лид",
      "Исполнитель",
      "Ревьюер",
    ]);
    await role.form.getByRole("option", { name: "Лид", exact: true }).click();
    expect(await start(page)).toMatchObject({
      role: { key: expect.stringMatching(/^role-development-/) },
      control: { set: "lead" },
      prompt: introductions.lead,
    });
  },
);

test(
  "a manual choice and a changed task survive an area change and reload",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
  async ({ page }) => {
    await open(page, { roles: noLead });
    const role = await add(page);
    await role.choose("Ревьюер");
    await role.task.fill("Проверь отчёт");
    await role.area("Разработка").check();
    await page.reload();
    await expect(role.who).toHaveText("Ревьюер");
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
    await expect(role.who).toHaveText("Лид");
    await expect(role.task).toHaveValue("Проверь проект");
  },
);

for (const [screen, path] of [
  ["Overview", ""],
  ["Agents", "&tab=agents"],
] as const) {
  test(
    `${screen} offers a named, editable PM with the PM task`,
    {
      tag: "@nightly-webkit",
      annotation: {
        type: "why-engines",
        description:
          "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
      },
    },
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
      await expect(role.name).toHaveValue("ПМ");
      await expect(role.who).toHaveText("ПМ");
      await expect(role.task).toHaveValue(introductions.pm);
      await role.name.fill("Руководитель");
      await role.area("Дизайн").check();
      await expect(role.name).toHaveValue("Руководитель");
      await expect(role.who).toHaveText("ПМ");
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
    await open(page, {}, "");
    await page.goto(`/?project=${singleId}`);
    await expect(
      page.getByRole("region", { name: "Агент проекта" }),
    ).toBeVisible();
    await expect(addPm(page)).toHaveCount(0);
    await expect(page.getByText(notice, { exact: true })).toHaveCount(0);
  },
);

test(
  "the waiting row asks before removing the only PM",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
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
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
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
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description:
        "The touch form and its native focus and scrolling run in Chromium and in WebKit on phones.",
    },
  },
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
    await expect(role.who).toHaveText("Исполнитель");
    await role.who.click();
    await expect(role.form.getByRole("option")).toHaveText([
      "Лид",
      "Исполнитель",
      "Ревьюер",
    ]);
    await role.form
      .getByRole("option", { name: "Ревьюер", exact: true })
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
  await role.choose(development ? "Исполнитель" : "ПМ");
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
const frameTerminals = terminals.map((terminal) => ({
  ...terminal,
  agent: {
    ...terminal.agent!,
    state: "running" as const,
    session: {
      ...terminal.agent!.session,
      verification: "verified" as const,
      resumable: true,
    },
  },
}));
const frameRoles = roles.map((role) =>
  role.terminal_id
    ? {
        ...role,
        state: "running" as const,
        session: frameTerminals.find((tab) => tab.id === role.terminal_id)!
          .agent.session,
        control: {
          ...role.control!,
          started_by: { kind: "owner" as const },
          keep: null,
          launch: {
            ...role.control!.launch!,
            state: "brief_running" as const,
            evidence: "UserPromptSubmit",
            reason: undefined,
          },
        },
      }
    : role,
);
const frameSetup: Partial<ControlSetup> = {
  teamFrames: true,
  terminals: frameTerminals,
  ci: {
    state: "ready",
    runs: [
      {
        number: 28,
        workflow: "CI",
        branch: "main",
        head_sha: "a".repeat(40),
        status: "passed",
        started_at: ago(12),
        duration_seconds: 120,
      },
    ],
  },
  usageLimits: {
    as_of: ago(0),
    fresh_ms: 600_000,
    next_change_at: null,
    accounts: [
      {
        account_id: mainAccount,
        client: "claude_code",
        label: "Claude, основной",
        kind: "subscription",
        is_default: true,
        sign_in: "signed_in",
        reading: {
          state: "fresh",
          source: "claude_statusline",
          read_at: ago(2),
          completeness: "complete",
          headline: null,
          windows: [
            {
              name: "five_hour",
              class: "five_hour",
              used_percent: 32,
              reached: false,
              resets_at: ahead(90),
              window_minutes: 300,
              ends_at: ahead(90),
              ends_by: "reset",
              state: "current",
            },
          ],
        },
        projects: [
          { project_id: teamId, name: "Платёжный шлюз", relations: ["bound"] },
        ],
      },
    ],
  },
};
for (const width of [390, 800, 1024, 1200, 1440]) {
  test(
    `ADE-843 PM frames at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "The PM needs the phone, short tablet, both rail breakpoints and the desktop layout.",
      },
    },
    async ({ page }, info) => {
      test.setTimeout(90_000);
      await page.setViewportSize({
        width,
        height: width === 800 ? 600 : width === 390 ? 844 : 950,
      });
      const frame = async (name: string, target: Locator) => {
        await expect(target).toBeVisible();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await target.evaluate((element) =>
          element.scrollIntoView({ block: "center", behavior: "instant" }),
        );
        await expect(target).toBeInViewport({ ratio: 1 });
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`ade-843-${width}-${name}.png`),
          animations: "disabled",
        });
      };
      const role = fields(page);
      const form = async (name: string) => {
        await frame(name + "-name", role.name);
        await frame(name, role.who);
        await frame(name + "-task", role.task);
        await frame(name + "-start", role.start);
      };
      await open(
        page,
        {
          ...frameSetup,
          roles: frameRoles.filter((role) => role.id !== leadRole),
          launches: ["started", "started"],
        },
        "",
      );
      await frame("overview", addPm(page));
      await addPm(page).click();
      await expect(role.who).toHaveText("ПМ");
      await form("overview-after");
      await role.form
        .getByRole("button", { name: "Отмена", exact: true })
        .click();
      await frame("agents", addPm(page));
      await addPm(page).click();
      await expect(role.who).toHaveText("ПМ");
      await form("agents-after");
      await role.start.click();
      await expect(role.form).toBeHidden();
      await frame(
        "pm-started",
        page.locator(".agent-row").filter({ hasText: "ПМ" }),
      );
      await page.goto(`/?project=${teamId}&tab=agents`);
      await add(page);
      await frame("add-role", role.area("Разработка"));
      await role.area("Разработка").check();
      await expect(role.who).toHaveText("Лид");
      await form("development-after");
      await frame("development-choice", role.who);
      await role.who.click();
      await expect(role.form.getByRole("option")).toHaveCount(4);
      await shot(page, {
        path: info.outputPath(`ade-843-${width}-development-options.png`),
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await role.start.click();
      await expect(role.form).toBeHidden();
      await frame(
        "lead-started",
        page.locator(".agent-row").filter({ hasText: "Разработка" }),
      );
    },
  );

  test(
    `ADE-843 removal frames at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "The question and its buttons must be legible on phone, short tablet, both rail breakpoints and desktop.",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({
        width,
        height: width === 800 ? 600 : width === 390 ? 844 : 950,
      });
      const capture = async (name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-843-${width}-${name}.png`),
          animations: "disabled",
        });
      };
      await open(
        page,
        {
          ...frameSetup,
          roles: frameRoles.map((role) =>
            role.id === workerRole
              ? {
                  ...role,
                  title: "ПМ",
                  key: "pm",
                  control: { ...role.control!, set: "pm" },
                }
              : role,
          ),
          dialogueTurn: null,
          dialogueItems: [
            {
              kind: "message",
              offset: 0,
              n: 0,
              at: ago(1),
              role: "assistant",
              text: "Я ПМ проекта. С чего начнём?",
              truncated: false,
            },
          ],
          terminals: frameTerminals.map((terminal) =>
            terminal.id === workerTerminal
              ? {
                  ...terminal,
                  title: "ПМ",
                  title_user: "ПМ",
                }
              : terminal,
          ),
        },
        `&tab=terminals&terminal=${workerTerminal}`,
      );
      const header = page.locator(".project-terminals .role-tab-header");
      await header.getByRole("button", { name: "Ещё действия" }).click();
      const remove = header.getByRole("button", {
        name: "Удалить роль",
        exact: true,
      });
      await expect(remove).toBeVisible();
      await remove.scrollIntoViewIfNeeded();
      await capture("tab-menu");
      await remove.click();
      const question = header.locator(".role-tab-remove");
      await expect(question).toContainText(warning);
      await question.scrollIntoViewIfNeeded();
      await capture("tab-question");
      await question.getByRole("button", { name: "Отмена" }).click();
      await expect(question).toHaveCount(0);
      await capture("tab-cancelled");
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await remove.click();
      await question.getByRole("button", { name: "Удалить роль" }).click();
      await expect(header.locator(".role-tab-remove")).toHaveCount(0);
      await page.getByRole("tab", { name: "Агенты", exact: true }).click();
      await expect(addPm(page)).toBeVisible();
      await addPm(page).scrollIntoViewIfNeeded();
      await capture("tab-removed");
    },
  );

  test(
    `ADE-843 waiting PM frames at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "The waiting row stacks at narrow widths and is a table at desktop widths.",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({
        width,
        height: width === 800 ? 600 : width === 390 ? 844 : 950,
      });
      const waiting = frameRoles.map((role) =>
        role.id === leadRole
          ? {
              ...role,
              key: "pm",
              title: "ПМ",
              control: { ...role.control!, set: "pm" as const },
            }
          : role,
      );
      await open(page, {
        ...frameSetup,
        roles: waiting,
        planPreviews: {
          [leadRole]: {
            active: null,
            outcome: null,
            choice: null,
            next: {
              account_id: mainAccount,
              client: "claude_code",
              model: "claude-opus-5-5",
              transition: "start",
            },
            reason: null,
            retry_at: null,
            limits: [],
            auto_move: false,
            skipped: [],
          },
        },
      });
      const button = page.getByRole("button", { name: "Убрать роль «ПМ»" });
      const capture = async (name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-843-${width}-${name}.png`),
          animations: "disabled",
        });
      };
      await button.scrollIntoViewIfNeeded();
      await capture("waiting");
      await button.click();
      const question = page.locator(".roster-item .core-confirm");
      await expect(question).toContainText(warning);
      await question.scrollIntoViewIfNeeded();
      await capture("waiting-question");
      await question.getByRole("button", { name: "Отмена" }).click();
      await expect(question).toHaveCount(0);
      await capture("waiting-cancelled");
    },
  );
}
