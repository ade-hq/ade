import { expect, test, type Page } from "@playwright/test";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  mainAccount,
  roles,
  serverApproval,
  singleId,
  teamId,
  terminals,
} from "./support/control-core";

test.use({ viewport: { width: 1440, height: 900 } });

test("@chromium replacing a local role leaves the account's model at its default", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === singleId)!;
  const role = roles.find((item) => item.project_id === singleId)!;
  const agent = {
    ...tab.agent!,
    client: "open_code2" as const,
    session: {
      ...tab.agent!.session,
      client: "open_code2" as const,
      id: "ses_fixture",
      verification: "verified" as const,
      resumable: true,
    },
    model: "ade-local/work",
    effort: null,
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    handoverFiles: [],
    accounts: [{ ...accounts[0]!, client: agent.client, label: "OpenCode 2" }],
    roles: [
      {
        ...role,
        client: agent.client,
        session: agent.session,
        model: agent.model,
        effort: null,
        local: { address: "http://nas:11434/v1", model: "work" },
      },
    ],
    terminals: [{ ...tab, agent, accounts: [] }],
  });
  await page.goto(`/?project=${singleId}`);
  const header = page
    .getByRole("region", { name: "Агент проекта" })
    .getByRole("region", { name: "Агент", exact: true });
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header
    .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
    .click();
  const form = header.getByRole("form", { name: "Заменить агента" });
  await expect(
    form.getByRole("combobox", { name: "Модель", exact: true }),
  ).toContainText("По умолчанию");
});

test("@chromium a stopped server leaves the model and the refusal on the tab and explains a refused resume", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === singleId)!;
  const role = roles.find((item) => item.project_id === singleId)!;
  const session = {
    ...tab.agent!.session,
    client: "open_code2" as const,
    id: "ses_fixture",
    verification: "verified" as const,
    resumable: true,
  };
  const agent = {
    ...tab.agent!,
    client: session.client,
    model: "ade-local/work",
    effort: null,
    state: "ended" as const,
    session,
    last_error: "local_server",
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    launches: ["local_server"],
    roles: [
      {
        ...role,
        client: agent.client,
        model: agent.model,
        effort: null,
        state: agent.state,
        session,
        local: {
          address: "http://nas:11434/v1",
          model: "work",
          context: 24000,
        },
      },
    ],
    terminals: [{ ...tab, state: "exited", agent, accounts: [] }],
  });
  await page.goto(`/?project=${singleId}&tab=terminals&terminal=${tab.id}`);
  const source = page.locator(".terminal-head .role-tab-local");
  await expect(source).toContainText("Ваш сервер моделей · work");
  await expect(source).toContainText("быстро забывать");
  const stopped =
    "Сервер моделей не ответил. Проверьте его, затем продолжите работу агента.";
  await expect(source.getByRole("alert")).toHaveText(stopped);
  await page
    .locator(".stopped-role")
    .getByRole("button", { name: "Запустить", exact: true })
    .click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find(
          (item) => item.op === "agent.relaunch",
        )?.args,
    )
    .toEqual({
      role_id: role.id,
      expect_generation: tab.generation,
      session: "resume",
    });
  await expect(
    page
      .locator(".stopped-answer")
      .getByRole("alert")
      .locator("p:not(.core-error-detail)"),
  ).toHaveText(stopped);
});

test("@chromium approval names the server, model and worktree of the requested start", async ({
  page,
}) => {
  const approval = serverApproval();
  await addControlCore(page, {
    available: true,
    approvals: [approval],
    sessions: [],
    consents: [],
  });
  await page.goto(`/?project=${teamId}`);
  const row = page.locator(`[data-approval="${approval.id}"]`);
  await row.locator(".approval-row").click();
  await expect(row).toContainText("http://nas:11434/v1 · work");
  await expect(row).toContainText("f-412-card-form");
});

test("@chromium the replacement preview asks for the chosen server without an account", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === singleId)!;
  const role = roles.find((item) => item.project_id === singleId)!;
  const choice = { address: "http://nas:11434/v1", model: "work" };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [role],
    terminals: [tab],
    handoverFiles: [],
    localModels: {
      minimum: 6044,
      models: [{ id: "work", context: 24000, tools: null }],
    },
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
  await page.goto(`/?project=${singleId}`);
  const header = page
    .getByRole("region", { name: "Агент проекта" })
    .getByRole("region", { name: "Агент", exact: true });
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header
    .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
    .click();
  const form = header.getByRole("form", { name: "Заменить агента" });
  await form.getByRole("switch", { name: "Ваш сервер моделей" }).click();
  await form.getByLabel("Адрес сервера").fill(choice.address);
  await form.getByRole("button", { name: "Проверить сервер" }).click();
  await form.getByRole("combobox", { name: "Модель", exact: true }).click();
  await page.getByRole("option", { name: "work", exact: true }).click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find(
          (item) => item.op === "agent.handover_pack",
        )?.args,
    )
    .toEqual({
      role_id: role.id,
      target: { client: "open_code2", session: "new", local: choice },
    });
  await expect(form.locator('button[type="submit"]')).toBeEnabled();
});

/** A project with an account plan, which gives accounts to its roles. */
const planned = {
  outcome: null,
  active: null,
  limits: [],
  skipped: [],
  next: null,
  reason: "vendor_limit_reached" as const,
  retry_at: null,
  auto_move: true,
  choice: null,
};

const detected = [
  {
    client: "open_code2" as const,
    installed: true,
    program: null,
    version: null,
    home_variable: null,
    default_home: "/home/user/.config/opencode",
    multi_account: true,
    checked_at: ago(1),
    local_server: {
      platform: "linux" as const,
      qualified: true,
      versions: "2.4.1 / 2.5.1",
    },
  },
];

/** The single agent's tab and role, on a person's own server. */
function onOwnServer() {
  const tab = terminals.find((item) => item.project_id === singleId)!;
  const role = roles.find((item) => item.project_id === singleId)!;
  const session = {
    ...tab.agent!.session,
    client: "open_code2" as const,
    id: "ses_fixture",
    verification: "verified" as const,
    resumable: true,
  };
  const agent = {
    ...tab.agent!,
    client: session.client,
    model: "ade-local/work",
    effort: null,
    session,
  };
  return {
    tab: { ...tab, agent, accounts: [] },
    role: {
      ...role,
      client: agent.client,
      session,
      model: agent.model,
      effort: null,
      local: { address: "http://nas:11434/v1", model: "work" },
    },
  };
}

async function replacing(page: Page) {
  await page.goto(`/?project=${singleId}`);
  const header = page
    .getByRole("region", { name: "Агент проекта" })
    .getByRole("region", { name: "Агент", exact: true });
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header
    .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
    .click();
  return header.getByRole("form", { name: "Заменить агента" });
}

test("@chromium a project with an account plan replaces an agent onto the person's own server", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === singleId)!;
  const role = roles.find((item) => item.project_id === singleId)!;
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [role],
    terminals: [tab],
    handoverFiles: [],
    launches: ["started"],
    planPreviews: { [role.id]: planned },
    localModels: {
      minimum: 6044,
      models: [{ id: "work", context: 24000, tools: true }],
    },
    clients: detected,
  });
  const form = await replacing(page);
  await form.getByRole("switch", { name: "Ваш сервер моделей" }).click();
  await form.getByLabel("Адрес сервера").fill("http://nas:11434/v1");
  await form.getByRole("button", { name: "Проверить сервер" }).click();
  await form.locator('button[type="submit"]').click();
  await expect
    .poll(
      async () =>
        (await controlRequests(page)).find(
          (item) => item.op === "agent.relaunch",
        )?.args,
    )
    .toMatchObject({
      role_id: role.id,
      session: "new",
      local: { address: "http://nas:11434/v1", model: "work" },
    });
});

test("@chromium a local role's session is not offered to an account before the core answers", async ({
  page,
}) => {
  const { tab, role } = onOwnServer();
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [{ ...accounts[0]!, client: "open_code2", label: "OpenCode 2" }],
    roles: [role],
    terminals: [tab],
  });
  const form = await replacing(page);
  await expect(
    form.getByRole("radio", { name: "Продолжить эту сессию" }),
  ).toBeDisabled();
});

test("@chromium a local role's tab in Terminals says nothing of the project's account plan", async ({
  page,
}) => {
  const activeAccount = accounts.find((item) => item.id === mainAccount)!;
  const account = {
    tab: terminals.find((item) => item.project_id === singleId)!,
    role: roles.find((item) => item.project_id === singleId)!,
  };
  const own = onOwnServer();
  const ownId = "01a254bc-f780-7003-8003-5eed00000079";
  const ownTab = {
    ...own.tab,
    id: "01a254bc-f780-7002-8002-5eed00000079",
    title: "Свой сервер",
    agent: { ...own.tab.agent, role_id: ownId },
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [
      account.role,
      { ...own.role, id: ownId, key: "own", terminal_id: ownTab.id },
    ],
    terminals: [account.tab, ownTab],
    planPreviews: {
      [account.role.id]: {
        ...planned,
        active: { account_id: activeAccount.id, client: activeAccount.client },
      },
    },
  });
  await page.addInitScript(() => {
    type Bridge = {
      invoke(command: string, args: unknown): Promise<unknown>;
    };
    const host = window as unknown as { __TAURI_INTERNALS__?: Bridge };
    const decoder = new TextDecoder();
    const holdPlan = (bridge: Bridge) => {
      const invoke = bridge.invoke;
      bridge.invoke = async (command, args) => {
        if (command === "core_send") {
          const body = args as Uint8Array;
          const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
            op?: string;
          };
          if (frame.op === "account.plan.preview") return null;
        }
        return invoke(command, args);
      };
    };
    const bridge = host.__TAURI_INTERNALS__;
    if (bridge) {
      holdPlan(bridge);
    } else {
      // Playwright does not guarantee the order of init scripts.
      Object.defineProperty(host, "__TAURI_INTERNALS__", {
        configurable: true,
        set(value: Bridge) {
          holdPlan(value);
          Object.defineProperty(host, "__TAURI_INTERNALS__", {
            configurable: true,
            writable: true,
            value,
          });
        },
      });
    }
  });
  await page.goto(
    `/?project=${singleId}&tab=terminals&terminal=${account.tab.id}`,
  );
  const plan = page.locator(".account-plan-status:visible");
  // The plan is read by now: the account's tab shows it.
  await expect(plan).toHaveCount(1);
  await expect(plan).toContainText(activeAccount.label);
  await page.getByRole("tab", { name: /Свой сервер/ }).click();
  await expect(page.locator(".role-tab-local:visible")).toBeVisible();
  await expect(plan).toHaveCount(0);
});

test("@chromium both rosters name a local role's server and its plain model", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === teamId)!;
  const worker = roles.find((item) => item.id === tab.agent!.role_id)!;
  const lead = roles.find(
    (item) => item.project_id === teamId && item.key === "lead",
  )!;
  const own = {
    client: "open_code2" as const,
    model: "ade-local/work",
    effort: null,
    local: { address: "http://nas:11434/v1", model: "work" },
  };
  const session = { ...tab.agent!.session, client: own.client };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    roles: [
      { ...worker, ...own, session, terminal_id: tab.id, state: "running" },
      // The core keeps a waiting role's model with its server alone.
      { ...lead, ...own, model: null },
    ],
    terminals: [
      {
        ...tab,
        agent: { ...tab.agent!, client: own.client, model: own.model, session },
        accounts: [],
      },
    ],
  });
  for (const [url, list] of [
    [`/?project=${teamId}&tab=agents`, ".project-body"],
    ["/?section=agents", ".global-roster"],
  ] as const) {
    await page.goto(url);
    if (list === ".project-body")
      await page.locator(".row-fold-toggle").click();
    const rows = page.locator(`${list} .agent-row`).filter({ visible: true });
    await expect(rows.locator(".agent-row-account")).toHaveText([
      "Ваш сервер моделей",
      "Ваш сервер моделей",
    ]);
    await expect(rows.locator(".agent-row-model")).toHaveText([/work/, /work/]);
    await expect(
      rows.locator(".agent-row-model").filter({ hasText: "ade-local" }),
    ).toHaveCount(0);
  }
});

test("@chromium the overview names a local PM's server and plain model", async ({
  page,
}) => {
  const tab = terminals.find((item) => item.project_id === teamId)!;
  const worker = roles.find((item) => item.id === tab.agent!.role_id)!;
  const own = {
    client: "open_code2" as const,
    model: "ade-local/work",
    effort: null,
  };
  const session = { ...tab.agent!.session, client: own.client };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    roles: [
      {
        ...worker,
        ...own,
        key: "pm",
        control: undefined,
        session,
        terminal_id: tab.id,
        state: "running",
        local: { address: "http://nas:11434/v1", model: "work" },
      },
    ],
    terminals: [
      {
        ...tab,
        agent: { ...tab.agent!, ...own, session },
        accounts: [],
      },
    ],
  });
  await page.goto(`/?project=${teamId}`);
  const card = page.locator(".ov-pm-body");
  await expect(card.locator(".ov-pm-account")).toHaveText("Ваш сервер моделей");
  const model = card.locator(".ov-picker-value");
  await expect(model).toHaveText("OpenCode 2 · work");
  await expect(model).toHaveAttribute("aria-description", "work");
});

test("@chromium a local role's replacement is offered again once the server is switched off before a new check", async ({
  page,
}) => {
  const { tab, role } = onOwnServer();
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [{ ...accounts[0]!, client: "open_code2", label: "OpenCode 2" }],
    roles: [role],
    terminals: [tab],
    handoverFiles: [],
    localModels: {
      minimum: 6044,
      models: [{ id: "work", context: 24000, tools: true }],
    },
    clients: detected,
  });
  const form = await replacing(page);
  const submit = form.locator('button[type="submit"]');
  await expect(submit).toBeEnabled();
  const toggle = form.getByRole("switch", { name: "Ваш сервер моделей" });
  await toggle.click();
  await form.getByLabel("Адрес сервера").fill("http://nas:11434/v1");
  await form.getByRole("button", { name: "Проверить сервер" }).click();
  await expect(
    form.getByRole("combobox", { name: "Модель", exact: true }),
  ).toHaveText("work");
  await expect(submit).toBeEnabled();
  await form.getByLabel("Адрес сервера").fill("http://nas:11434/v2");
  await expect(submit).toBeDisabled();
  await toggle.click();
  await expect(submit).toBeEnabled();
});

/** A role on a person's own server that waits for its first start, as the core keeps it. */
function waitingOnOwnServer() {
  const lead = roles.find(
    (item) => item.project_id === teamId && item.key === "lead",
  )!;
  return {
    ...lead,
    client: "open_code2" as const,
    model: null,
    effort: null,
    local: { address: "http://nas:11434/v1", model: "work" },
  };
}

test("@chromium a waiting role on a person's own server starts with no account at all", async ({
  page,
}) => {
  const waiting = waitingOnOwnServer();
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    terminals: [],
    roles: [waiting],
    launches: ["started"],
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  const row = page.locator(".project-body .roster-item");
  await expect(row.locator(".agent-row-model")).toContainText("work");
  await expect(row.locator(".saved-role-start")).toHaveCount(0);
  await row.getByRole("button", { name: /^Запустить/ }).click();
  const starts = async () =>
    (await controlRequests(page)).filter((item) => item.op === "agent.start");
  await expect.poll(async () => (await starts()).length).toBe(1);
  const [start] = await starts();
  expect(start!.args).toMatchObject({
    client: "open_code2",
    local: waiting.local,
  });
  expect(start!.args).not.toHaveProperty("account_id");
  expect(start!.args).not.toHaveProperty("model");
});

test("@chromium the one agent waiting on a person's own server names its model", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    terminals: [],
    roles: [{ ...waitingOnOwnServer(), project_id: singleId, key: "agent" }],
  });
  await page.goto(`/?project=${singleId}`);
  await expect(page.locator(".single-agent-row-client:visible")).toContainText(
    "work",
  );
});
