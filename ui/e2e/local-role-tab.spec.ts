import { expect, test } from "@playwright/test";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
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
  await header.getByRole("button", { name: "Заменить агента…" }).click();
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
  await header.getByRole("button", { name: "Заменить агента…" }).click();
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
