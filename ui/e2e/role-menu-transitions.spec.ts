import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ahead,
  roles,
  spareAccount,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
const replace = "Заменить агента, модель или аккаунт…";
const move = "Перенести сессию на другой аккаунт…";
const newSession = "Новая сессия получит контекст прежней.";
const sameSession = "Разговор продолжится с того же места.";
const transferActions =
  /^(Заменить агента.*…|Сменить аккаунт…|Перенести сессию на другой аккаунт…)$/;

test.use({ viewport: { width: 390, height: 844 } });

async function openRole(
  page: Page,
  state: "working" | "movable" | "file-unavailable",
) {
  const atLimit = state !== "working";
  const roleState = atLimit ? "at_limit" : "waiting_input";
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: accounts.map((account) =>
      account.id === spareAccount ? { ...account, overage: "none" } : account,
    ),
    roles: roles.map((role) =>
      role.id === workerRole ? { ...role, state: roleState } : role,
    ),
    terminals: terminals.map((terminal) => {
      const agent = terminal.agent;
      if (terminal.id !== workerTerminal || !agent) return terminal;
      return {
        ...terminal,
        agent: {
          ...agent,
          state: roleState,
          session: {
            ...agent.session,
            verification: "verified",
            resumable: state !== "file-unavailable",
          },
          limit: atLimit
            ? { kind: "usage_limit", resets_at: ahead(30), source: "forwarder" }
            : null,
          usage: {
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: null,
          },
        },
      };
    }),
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const header = page.locator(".project-terminals .role-tab-header");
  if (state === "movable")
    await expect(header.locator(".role-tab-limit")).toBeVisible();
  return header;
}

async function openRoleMenu(
  page: Page,
  state: "working" | "movable" | "file-unavailable",
) {
  const header = await openRole(page, state);
  const more = "Ещё действия";
  await header.getByRole("button", { name: more, exact: true }).click();
  return {
    header,
    menu: header.getByRole("group", { name: more, exact: true }),
  };
}

test(
  "@chromium role menu offers one replacement away from a limit",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    const { header, menu } = await openRoleMenu(page, "working");
    await expect(
      menu.getByRole("button", { name: transferActions }),
    ).toHaveCount(1);
    const replacement = menu.getByRole("button", {
      name: replace,
      exact: true,
    });
    await expect(replacement).toHaveAccessibleDescription(newSession);
    await shot(page, { path: info.outputPath("menu-one-ru-390.png") });
    await replacement.click();
    await expect(
      header.getByRole("form", { name: "Заменить агента", exact: true }),
    ).toBeVisible();
  },
);

test(
  "@chromium role menu offers replacement and move at a movable limit",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    const { header, menu } = await openRoleMenu(page, "movable");
    const choices = menu.getByRole("button", { name: transferActions });
    await expect(choices).toHaveText([replace, move]);
    await expect(choices.first()).toHaveAccessibleDescription(newSession);
    await expect(choices.last()).toHaveAccessibleDescription(sameSession);
    await shot(page, { path: info.outputPath("menu-two-ru-390.png") });
    await choices.last().click();
    await expect(
      header.getByRole("form", {
        name: "Перенести на другой аккаунт",
        exact: true,
      }),
    ).toBeVisible();
  },
);

test("@webkit role menu shows the blocked move reason above the new-session line", async ({
  page,
}, info) => {
  const { menu } = await openRoleMenu(page, "file-unavailable");
  const reason = "Файл сессии недоступен.";
  const choices = menu.getByRole("button", { name: transferActions });
  await expect(choices).toHaveCount(1);
  await expect(choices.first()).toHaveAccessibleName(replace);
  await expect(choices.first()).toHaveAccessibleDescription(
    `${reason} ${newSession}`,
  );
  const description = choices.first().locator("..");
  const why = description.getByText(reason, { exact: true });
  await expect(why).toBeVisible();
  const consequence = description.getByText(newSession, { exact: true });
  await expect(consequence).toBeVisible();
  const reasonBox = await why.boundingBox();
  const lineBox = await consequence.boundingBox();
  expect(reasonBox!.y + reasonBox!.height).toBeLessThanOrEqual(lineBox!.y);
  await shot(page, { path: info.outputPath("menu-blocked-ru-390.png") });
});

test(
  "@chromium English account search offers the move at a movable limit",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    const header = await openRole(page, "movable");
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", {
      name: "Command palette",
      exact: true,
    });
    await palette.getByRole("combobox").fill("change account");
    await expect(
      palette.getByRole("option", {
        name: "Replace agent, model, or account…",
        exact: true,
      }),
    ).toBeVisible();
    await palette
      .getByRole("option", {
        name: "Move session to another account…",
        exact: true,
      })
      .click();
    await expect(
      header.getByRole("form", {
        name: "Move to another account",
        exact: true,
      }),
    ).toBeVisible();
  },
);
