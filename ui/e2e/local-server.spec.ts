import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  singleId,
  teamId,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  refuseFromLoad,
  releaseAnswers,
} from "./support/late-answer";

const address = "http://nas:11434/v1";
const keyId = "01a254bc-f780-7009-8009-5eed00000009";
const listed = {
  minimum: 6044,
  models: [
    { id: "tiny", context: 6043, tools: true },
    { id: "chat", context: 64000, tools: false },
    { id: "work", context: 24000, tools: null },
    { id: "unknown", context: null, tools: true },
  ],
};

async function form(
  page: Page,
  answer: ControlSetup["localModels"],
  platform: "linux" | "macos" | "windows" = "linux",
  english = false,
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    terminals: [],
    roles: [],
    localModels: answer,
    launches: ["started"],
    clients: [
      {
        client: "open_code2",
        installed: platform === "linux",
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: {
          platform,
          qualified: platform === "linux",
          versions: "2.4.1 / 2.5.1",
        },
      },
    ],
  });
  await page.goto(`/?project=${singleId}`);
  await page
    .getByRole("button", {
      name: english ? "Start the agent" : "Запустить агента",
      exact: true,
    })
    .click();
  const fields = page.locator(".single-agent-start:visible");
  await fields
    .getByRole("switch", {
      name: english ? "Your model server" : "Ваш сервер моделей",
    })
    .click();
  const start = fields.locator('button[type="submit"]');
  return {
    fields,
    start,
    check: fields.getByRole("button", {
      name: english ? "Check server" : "Проверить сервер",
    }),
  };
}

async function choose(page: Page, id: string) {
  await page.getByRole("combobox", { name: "Модель", exact: true }).click();
  await page.getByRole("option", { name: id, exact: true }).click();
}

test.use({ viewport: { width: 1440, height: 900 } });

test("@chromium the server sets the choices, only explicit refusals block a start", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, {
    ...listed,
    key_id: keyId,
  });
  const heading = page.locator(".single-agent-row-client");
  await expect(heading).toHaveText(/OpenCode 2 · Ваш сервер моделей/);
  await expect(page.getByText("Лимиты агента", { exact: true })).toHaveCount(0);
  await expect(start).toHaveAccessibleName("Запустить OpenCode 2");
  await fields.getByLabel("Адрес сервера").fill(address);
  await fields.getByLabel("Ключ сервера").fill("fixture-credential");
  await expect(fields.getByText(/доступ к трафику/)).toBeVisible();
  await check.click();
  await expect(
    fields.getByRole("combobox", { name: "Модель", exact: true }),
  ).toHaveText("Выберите модель");
  await expect(start).toBeDisabled();
  await choose(page, "tiny");
  await expect(
    fields.getByText(/Увеличьте контекст в настройках сервера/),
  ).toBeVisible();
  await expect(start).toBeDisabled();
  await choose(page, "chat");
  await expect(fields.getByText(/не умеет работать/)).toBeVisible();
  await expect(start).toBeDisabled();
  await choose(page, "unknown");
  await expect(fields.getByText(/не сообщил размер/)).toBeVisible();
  await expect(start).toBeEnabled();
  await choose(page, "work");
  await expect(heading).toHaveText(/OpenCode 2 · work/);
  await expect(fields.getByText(/быстро забывать/)).toBeVisible();
  await expect(fields.getByText(/не сообщил, умеет ли/)).toBeVisible();
  await expect(start).toBeEnabled();
  await check.click();
  await expect(fields.getByText(/быстро забывать/)).toBeVisible();
  await expect(start).toBeEnabled();
  await start.click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find((r) => r.op === "agent.start")?.args,
    )
    .toMatchObject({
      client: "open_code2",
      local: { address, model: "work", key_id: keyId },
    });
  const sent = (await controlRequests(page)).find(
    (r) => r.op === "agent.start",
  )!.args;
  expect(sent).not.toHaveProperty("account_id");
  expect(sent).not.toHaveProperty("by_plan");
  expect(JSON.stringify(sent)).not.toContain("fixture-credential");
});

test("@chromium the start button follows a different client and the server switch", async ({
  page,
}) => {
  const { fields, start } = await form(page, listed);
  const toggle = fields.getByRole("switch", { name: "Ваш сервер моделей" });
  await toggle.click();
  await fields
    .getByRole("combobox", { name: "Программа агента", exact: true })
    .click();
  await page.getByRole("option", { name: "Qwen Code", exact: true }).click();
  await expect(start).toHaveAccessibleName("Запустить Qwen Code");
  await toggle.click();
  await expect(start).toHaveAccessibleName("Запустить OpenCode 2");
  await expect(start).toBeDisabled();
  await toggle.click();
  await expect(start).toHaveAccessibleName("Запустить Qwen Code");
});

test("@chromium the checked address and its catalogue reach the start", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, {
    ...listed,
    address,
    key_id: keyId,
    models: listed.models.slice(0, 3),
  });
  const input = fields.getByLabel("Адрес сервера");
  await expect(
    fields.getByText("Например, http://192.168.1.20:11434/v1"),
  ).toBeVisible();
  await input.fill("nas:11434");
  await fields.getByLabel("Ключ сервера").fill("fixture-credential");
  await check.click();
  await expect(input).toHaveValue(address);
  await expect(fields.getByText("Сервер ответил. Моделей: 3.")).toBeVisible();
  await choose(page, "tiny");
  await expect(fields.getByText(/Контекст tiny/)).toContainText(
    "6\u00a0043 токена",
  );
  await expect(start).toBeDisabled();
  await choose(page, "work");
  await expect(fields.getByText(/Контекст work/)).toContainText("32\u00a0000");
  await expect(start).toBeEnabled();
  await start.click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find((r) => r.op === "agent.start")?.args,
    )
    .toMatchObject({ local: { address, model: "work", key_id: keyId } });
});

test("@chromium the only usable model is selected after checking the server", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, {
    minimum: listed.minimum,
    models: listed.models.filter((item) => item.id !== "work"),
  });
  await fields.getByLabel("Адрес сервера").fill(address);
  await check.click();
  await expect(
    fields.getByRole("combobox", { name: "Модель", exact: true }),
  ).toHaveText("unknown");
  await expect(start).toBeEnabled();
});

test("@chromium a typed model is available only without a list and expires on address changes", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, {
    models: null,
    minimum: 10000,
  });
  const input = fields.getByLabel("Адрес сервера");
  await input.fill(address);
  await check.click();
  await fields.getByRole("textbox", { name: "Модель" }).fill("own/model");
  await expect(start).toBeEnabled();
  await input.fill("https://pc.lan/v1");
  await expect(start).toBeDisabled();
  await expect(fields.getByRole("textbox", { name: "Модель" })).toHaveCount(0);
});

for (const [answer, reason] of [
  [
    "silent",
    /Сервер моделей не ответил. Проверьте, запущен ли он и верный ли адрес./,
  ],
  ["key", /Проверьте ключ/],
  [
    { models: [], minimum: 10000 } satisfies ControlSetup["localModels"],
    /Запустите модель/,
  ],
] as const) {
  test(`@chromium ${String(reason)} leaves no manual entry`, async ({
    page,
  }) => {
    const { fields, start, check } = await form(page, answer);
    await fields.getByLabel("Адрес сервера").fill(address);
    await check.click();
    await expect(fields.getByText(reason)).toBeVisible();
    await expect(start).toBeDisabled();
    await expect(fields.getByRole("textbox", { name: "Модель" })).toHaveCount(
      0,
    );
  });
}

test("@chromium an unsupported system explains the disabled start", async ({
  page,
}) => {
  const { fields, start } = await form(page, listed, "windows");
  await expect(fields.getByText(/OpenCode на Windows/)).toBeVisible();
  await expect(start).toBeDisabled();
});

test.describe("@webkit a phone can reach the server fields and the choice", () => {
  test.use({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
  });
  test("the keyboard and touch can reach the whole form", async ({ page }) => {
    const { fields, check, start } = await form(page, listed);
    const input = fields.getByLabel("Адрес сервера");
    await input.fill(address);
    await input.focus();
    await page.keyboard.press("Tab");
    await expect(fields.getByLabel("Ключ сервера")).toBeFocused();
    await check.tap();
    await fields.getByRole("combobox", { name: "Модель", exact: true }).tap();
    await page.getByRole("option", { name: "work", exact: true }).tap();
    await start.scrollIntoViewIfNeeded();
    await expect(start).toBeInViewport();
    expect(
      await fields.evaluate((el) => el.scrollWidth <= el.clientWidth),
    ).toBe(true);
  });
});

test("@chromium a checked server stands in the form again on the way back and is checked before a start", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, {
    ...listed,
    address,
    key_id: keyId,
  });
  const input = fields.getByLabel("Адрес сервера");
  await input.fill(address);
  await fields.getByLabel("Ключ сервера").fill("fixture-credential");
  await check.click();
  await choose(page, "work");
  await expect(start).toBeEnabled();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(input).toHaveValue(address);
  await expect(fields.getByLabel("Ключ сервера")).toHaveAttribute(
    "placeholder",
    "••••••••",
  );
  const model = fields.getByRole("combobox", { name: "Модель", exact: true });
  await expect(model).toHaveText("work");
  await expect(start).toBeDisabled();
  await expect(start).toHaveAccessibleDescription(
    "Сервер нужно проверить снова: нажмите «Проверить сервер» у его адреса.",
  );
  await check.click();
  await expect(model).toBeEnabled();
  await expect(start).toHaveAccessibleDescription("");
  await expect(start).toBeEnabled();
  await expect(model).toHaveText("work");
  await start.click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find((r) => r.op === "agent.start")?.args,
    )
    .toMatchObject({ local: { address, model: "work", key_id: keyId } });
});

test("@chromium a server that no longer lists the model leaves it to be chosen", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, listed);
  await fields.getByLabel("Адрес сервера").fill(address);
  await check.click();
  await choose(page, "work");
  await expect(start).toBeEnabled();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await page.evaluate(() =>
    Object.assign(window, { ADE_CONTROL_MODELS_GONE: true }),
  );
  await check.click();
  const model = fields.getByRole("combobox", { name: "Модель", exact: true });
  await expect(model).toBeEnabled();
  await expect(model).not.toHaveText("work");
  await expect(start).toBeDisabled();
  await expect(start).toHaveAccessibleDescription(
    "Проверьте адрес сервера и выберите модель.",
  );
});

test("@chromium a server that came back with the form does not start before the system answers", async ({
  page,
}) => {
  const { fields, start, check } = await form(page, listed);
  await fields.getByLabel("Адрес сервера").fill(address);
  await check.click();
  await choose(page, "work");
  await expect(start).toBeEnabled();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await page.evaluate(() =>
    Object.assign(window, { ADE_CONTROL_HOLD_DETECT: true }),
  );
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await expect(
    page.getByRole("switch", { name: "Ваш сервер моделей" }),
  ).toBeChecked();
  await expect(start).toBeDisabled();
  // No line stands there while the system may still answer.
  await expect(start).toHaveAccessibleDescription("");
});

test("@chromium the keyboard keeps its place while the server is asked", async ({
  page,
}) => {
  const { fields } = await form(page, "held");
  await fields.getByLabel("Адрес сервера").fill(address);
  const check = fields.locator(".local-server-fields > button");
  await check.focus();
  await page.keyboard.press("Enter");
  await expect(check).toHaveText("Проверяем сервер…");
  // A button that becomes disabled loses the focus with the next frame.
  await page.evaluate(
    () =>
      new Promise((drawn) =>
        requestAnimationFrame(() => requestAnimationFrame(drawn)),
      ),
  );
  await expect(check).toBeFocused();
  await expect(check).toHaveAttribute("aria-disabled", "true");
});

/** «Новый проект» at its team step, with a server that lists one model. */
async function wizardTeam(page: Page) {
  await page.addInitScript(
    (draft) => {
      sessionStorage.setItem("ade.newProject", JSON.stringify(draft));
    },
    {
      title: "Shop",
      folder: "shop",
      mode: "team",
      agents: Object.fromEntries(
        ["pm", "lead"].map((agent) => [
          agent,
          { client: "claude_code", account: "", model: "", prompt: null },
        ]),
      ),
    },
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [accounts[0]!],
    createProject: true,
    localModels: {
      minimum: listed.minimum,
      models: [{ id: "work", context: 24000, tools: true }],
    },
    clients: [
      {
        client: "claude_code",
        installed: true,
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.claude",
        multi_account: true,
        checked_at: ago(1),
      },
      {
        client: "open_code2",
        installed: true,
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: {
          platform: "linux",
          qualified: true,
          versions: "2.4.1 / 2.5.1",
        },
      },
    ],
  });
  await page.goto("/?new=agents");
}

async function addRole(page: Page, title: string) {
  await page
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  const role = page.getByRole("region", { name: "Добавить роль" });
  await role.getByRole("combobox", { name: "Область" }).click();
  await page.getByRole("option", { name: /^Другая/ }).click();
  await role.getByLabel("Название роли", { exact: true }).fill(title);
  await role.getByRole("combobox", { name: "Почему роль постоянная" }).click();
  await page.getByRole("option", { name: /Согласования с вами/ }).click();
  await role
    .getByRole("button", { name: "Да, добавить роль", exact: true })
    .click();
}

const settings = (row: Locator) => row.locator("button[aria-expanded]").first();

for (const own of [0, 1])
  test(`@chromium removing the first added role keeps the other, the server's role being ${own ? "second" : "first"}`, async ({
    page,
  }) => {
    await wizardTeam(page);
    await addRole(page, "Aux");
    await addRole(page, "Ops");
    const chosen = page.locator(`[data-agent="added-${own}"]`);
    await settings(chosen).click();
    await chosen.getByRole("switch", { name: "Ваш сервер моделей" }).click();
    await chosen.getByLabel("Адрес сервера").fill(address);
    await chosen.getByRole("button", { name: "Проверить сервер" }).click();
    await expect(chosen.locator(".wizard-member-model")).toContainText(
      "Ваш сервер моделей · work",
    );
    const left = page.locator('[data-agent="added-0"]');
    await left.getByRole("button", { name: /^Убрать:/ }).click();
    await expect(page.locator('[data-agent="added-1"]')).toHaveCount(0);
    const summary = left.locator(".wizard-member-model");
    if (own === 0) {
      await expect(summary).not.toContainText("Ваш сервер моделей");
      return;
    }
    await expect(summary).toContainText("Ваш сервер моделей · work");
    await settings(left).click();
    await expect(left.getByLabel("Адрес сервера")).toHaveValue(address);
  });

test("@chromium removing a role added later leaves the address typed above it", async ({
  page,
}) => {
  await wizardTeam(page);
  await addRole(page, "Aux");
  await addRole(page, "Ops");
  const row = page.locator('[data-agent="added-0"]');
  await settings(row).click();
  await row.getByRole("switch", { name: "Ваш сервер моделей" }).click();
  await row.getByLabel("Адрес сервера").fill(address);
  await page
    .locator('[data-agent="added-1"]')
    .getByRole("button", { name: /^Убрать:/ })
    .click();
  await expect(page.locator('[data-agent="added-1"]')).toHaveCount(0);
  await expect(row.getByLabel("Адрес сервера")).toHaveValue(address);
});

test("@chromium switching the server off gives the role its client back", async ({
  page,
}) => {
  await wizardTeam(page);
  const row = page.locator('[data-agent="pm"]');
  await settings(row).click();
  const toggle = row.getByRole("switch", { name: "Ваш сервер моделей" });
  await toggle.click();
  await expect(row.getByLabel("Адрес сервера")).toBeVisible();
  await toggle.click();
  await expect(row.getByRole("combobox", { name: "CLI агента" })).toContainText(
    "Claude Code",
  );
});

test("@chromium a role on a person's own server says nothing of a missing account", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    localModels: listed,
    launches: ["no_account"],
    clients: [
      {
        client: "open_code2",
        installed: true,
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: {
          platform: "linux",
          qualified: true,
          versions: "2.4.1 / 2.5.1",
        },
      },
    ],
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await page
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  const form = page.locator(".core-role-form");
  await form.getByRole("textbox", { name: "Название роли" }).fill("Ревьюер");
  await form
    .getByRole("combobox", { name: "Программа агента", exact: true })
    .click();
  await page.getByRole("option", { name: /^OpenCode 2/ }).click();
  await form.getByRole("button", { name: "Запустить", exact: true }).click();
  const missing = form.getByText("Для OpenCode 2 нет аккаунта");
  await expect(missing).toBeVisible();
  const add = form.getByRole("button", {
    name: "Добавить аккаунт",
    exact: true,
  });
  await add.click();
  await expect(form.locator(".wizard-setup")).toBeVisible();
  await form.getByRole("switch", { name: "Ваш сервер моделей" }).click();
  await expect(form.locator(".wizard-setup")).toHaveCount(0);
  await expect(missing).toHaveCount(0);
  await expect(add).toHaveCount(0);
});

const openCodeAccount = {
  ...accounts[0]!,
  id: "01a254bc-f780-7006-8006-1c0000000791",
  client: "open_code2" as const,
  label: "Свой OpenCode",
  home: {
    ...accounts[0]!.home,
    path: "/accounts/open_code2",
    canonical_path: "/accounts/open_code2",
  },
};

const ownServerClients: ControlSetup["clients"] = [
  {
    client: "open_code2",
    installed: true,
    program: null,
    version: null,
    home_variable: null,
    default_home: "/home/user/.config/opencode",
    multi_account: true,
    checked_at: ago(1),
    local_server: {
      platform: "linux",
      qualified: true,
      versions: "2.4.1 / 2.5.1",
    },
  },
];

/** A project on a core whose answer about the system is still out. */
async function whileUnanswered(
  page: Page,
  path: string,
  setup: Partial<ControlSetup> = {},
) {
  await addLateAnswers(page, "account.detect");
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [openCodeAccount],
    clients: ownServerClients,
    launches: ["started"],
    ...setup,
  });
  await page.goto(path);
  // The launch order gives the account, which this fixture does not say by itself.
  await answerWith(page, "account.resolve", {
    account: openCodeAccount,
    binding: {
      client: "open_code2",
      account_id: openCodeAccount.id,
      resolved_by: "client_default",
    },
  });
}

/** Every field and button of the page but a switch, with where it stands. */
const places = (page: Page) =>
  page.evaluate(() =>
    [
      ...document.querySelectorAll(
        "input:not([role=switch]), textarea, button, [role=combobox]",
      ),
    ]
      .filter((element) =>
        element.checkVisibility({ visibilityProperty: true }),
      )
      .map((element) => {
        const { x, y, width, height } = element.getBoundingClientRect();
        const name =
          element.getAttribute("aria-label") ?? element.textContent?.trim();
        return { name, x, y, width, height };
      }),
  );

/** OpenCode, its account and a model, chosen in `form`. */
async function chooses(
  page: Page,
  form: Locator,
  /** `listed`: the form offers its models in a list, and the person types another. */
  { client = "Программа агента", listed = false } = {},
) {
  await form.getByRole("combobox", { name: client, exact: true }).click();
  await page.getByRole("option", { name: /^OpenCode 2/ }).click();
  await form.getByRole("combobox", { name: "Аккаунт", exact: true }).click();
  await page.getByRole("option", { name: /^Свой OpenCode/ }).click();
  if (listed) {
    await form.getByRole("combobox", { name: "Модель", exact: true }).click();
    await page.getByRole("option", { name: "Другая модель…" }).click();
  }
  await form
    .getByRole("textbox", { name: "Идентификатор модели", exact: true })
    .fill("anthropic/claude-sonnet-5-6");
}

/** The answer brings the switch into its place, and moves nothing else. */
async function switchComesInPlace(page: Page, form: Locator) {
  const toggle = form.getByRole("switch", { name: "Ваш сервер моделей" });
  await answerIsLate(page);
  await expect(toggle).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  const before = await places(page);
  await releaseAnswers(page);
  await expect(toggle).toBeVisible();
  expect(await places(page)).toEqual(before);
}

test("@webkit the role form keeps its place for the own server's switch", async ({
  page,
}) => {
  await whileUnanswered(page, `/?project=${teamId}&tab=agents`);
  await page
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  const form = page.locator(".core-role-form");
  await form.getByRole("textbox", { name: "Название роли" }).fill("Ревьюер");
  await chooses(page, form);
  await expect(
    form.getByRole("button", { name: "Запустить", exact: true }),
  ).toBeEnabled();
  await switchComesInPlace(page, form);
});

test("@webkit the one agent keeps its place for the own server's switch", async ({
  page,
}) => {
  await whileUnanswered(page, `/?project=${singleId}`, {
    terminals: [],
    roles: [],
  });
  await page
    .getByRole("button", { name: "Запустить агента", exact: true })
    .click();
  const form = page.locator(".single-agent-start:visible");
  await chooses(page, form, { listed: true });
  await expect(form.locator('button[type="submit"]')).toBeEnabled();
  await switchComesInPlace(page, form);
});

test("@webkit the replacement keeps its place for the own server's switch", async ({
  page,
}) => {
  await whileUnanswered(page, `/?project=${singleId}`, {
    handoverFiles: [],
  });
  const header = page
    .getByRole("region", { name: "Агент проекта" })
    .getByRole("region", { name: "Агент", exact: true });
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header
    .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
    .click();
  const form = header.getByRole("form", { name: "Заменить агента" });
  await chooses(page, form, { listed: true });
  await expect(form.locator('button[type="submit"]')).toBeEnabled();
  await switchComesInPlace(page, form);
});

test("@webkit the wizard's rows keep their place for the own server's switch", async ({
  page,
}) => {
  await page.addInitScript(
    (draft) => {
      sessionStorage.setItem("ade.newProject", JSON.stringify(draft));
    },
    {
      title: "Shop",
      folder: "shop",
      mode: "team",
      agents: Object.fromEntries(
        ["pm", "lead"].map((agent) => [
          agent,
          { client: "claude_code", account: "", model: "", prompt: null },
        ]),
      ),
    },
  );
  await whileUnanswered(page, "/?new=agents", {
    accounts: [accounts[0]!, openCodeAccount],
    createProject: true,
  });
  const row = page.locator('[data-agent="lead"]');
  await settings(row).click();
  await chooses(page, row, { client: "CLI агента", listed: true });
  await expect(
    page.getByRole("button", { name: "Далее", exact: true }),
  ).toBeEnabled();
  await switchComesInPlace(page, row);
});

// A start on an account does not wait for the answer, which may come late or not at all.
for (const answer of ["late", "refused"] as const)
  test(
    `a start on an OpenCode account does not wait for a ${answer} answer about the own server @nightly-webkit`,
    {
      annotation: {
        type: "why-engines",
        description: "a person presses Start, so WebKit sees it at night",
      },
    },
    async ({ page }) => {
      await addLateAnswers(
        page,
        answer === "late" ? "account.detect" : undefined,
      );
      if (answer === "refused") await refuseFromLoad(page, ["account.detect"]);
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [openCodeAccount],
        clients: ownServerClients,
        launches: ["started"],
      });
      await page.goto(`/?project=${teamId}&tab=agents`);
      await page
        .getByRole("button", { name: "Добавить роль", exact: true })
        .click();
      const form = page.locator(".core-role-form");
      await form
        .getByRole("textbox", { name: "Название роли" })
        .fill("Ревьюер");
      await chooses(page, form);
      await form
        .getByRole("button", { name: "Запустить", exact: true })
        .click();
      await expect(form).toBeHidden();
      const [start] = (await controlRequests(page)).filter(
        (item) => item.op === "agent.start",
      );
      expect(start!.args).toMatchObject({
        client: "open_code2",
        account_id: openCodeAccount.id,
        model: "anthropic/claude-sonnet-5-6",
      });
    },
  );

test("@chromium the one agent's form on the team's Agents tab says why its start is grey on the way back", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    terminals: [],
    roles: [],
    localModels: listed,
    launches: ["started"],
    clients: ownServerClients,
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  const fields = page.locator(".single-agent-start:visible");
  await fields.getByRole("switch", { name: "Ваш сервер моделей" }).click();
  await fields.getByLabel("Адрес сервера").fill(address);
  const check = fields.getByRole("button", { name: "Проверить сервер" });
  await check.click();
  await choose(page, "work");
  const start = fields.locator('button[type="submit"]');
  await expect(start).toBeEnabled();
  // The tab is put away and not taken down, unlike the form on «Обзор».
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  await expect(start).toBeDisabled();
  await expect(start).toHaveAccessibleDescription(
    "Сервер нужно проверить снова: нажмите «Проверить сервер» у его адреса.",
  );
  await check.click();
  await expect(start).toBeEnabled();
});
