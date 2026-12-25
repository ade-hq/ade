import { expect, test } from "@playwright/test";
import {
  addControlCore,
  controlRequests,
  roles,
  singleId,
  terminals,
} from "./support/control-core";

test.use({ viewport: { width: 1440, height: 900 } });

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
        },
      },
    ],
    terminals: [{ ...tab, state: "exited", agent, accounts: [] }],
  });
  await page.goto(`/?project=${singleId}&tab=terminals&terminal=${tab.id}`);
  const source = page.locator(".terminal-head .role-tab-local");
  await expect(source).toContainText("Ваш сервер моделей · work");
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
