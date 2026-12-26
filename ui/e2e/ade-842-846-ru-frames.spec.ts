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
test.use({ locale: "ru-RU" });

async function openRoleMenu(
  page: Page,
  state: "working" | "movable" | "file-unavailable",
  marked = false,
) {
  const atLimit = state !== "working";
  const roleState = atLimit ? "at_limit" : "waiting_input";
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    newRolesPermission: marked ? "full" : "default",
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
  const more = "Ещё действия";
  if (state === "movable")
    await expect(header.locator(".role-tab-limit")).toBeVisible();
  return {
    header,
    showMenu: () =>
      header.getByRole("button", { name: more, exact: true }).click(),
    menu: header.getByRole("group", { name: more, exact: true }),
  };
}

for (const width of [390, 800, 1024, 1200, 1440]) {
  test(`@webkit capture the Russian start form and role menu states at ${width}px`, async ({
    browser,
  }, info) => {
    const viewportFor = (width: number) => ({
      width,
      height: width === 390 ? 844 : width === 800 ? 600 : 950,
    });
    const screen = async (page: Page, name: string, width: number) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`${name}-ru-${width}.png`),
        animations: "disabled",
      });
    };
    const context = await browser.newContext({
      locale: "ru-RU",
      viewport: viewportFor(width),
    });
    try {
      const startPage = await context.newPage();
      await addControlCore(startPage, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
      });
      await startPage.goto(`/?project=${teamId}&tab=agents`);
      const add = "Добавить роль";
      await startPage.getByRole("button", { name: add, exact: true }).click();
      const start = startPage.getByRole("form", { name: add, exact: true });
      const program = start.getByRole("combobox", {
        name: "Программа агента",
        exact: true,
      });
      await program.click();
      await start
        .getByRole("option", { name: "Claude Code", exact: true })
        .click();
      await program.scrollIntoViewIfNeeded();
      await screen(startPage, "start-program", width);
      const language = start.getByRole("combobox", {
        name: "Язык ответов",
        exact: true,
      });
      const permission = start.getByRole("combobox", {
        name: "Доступ к компьютеру",
        exact: true,
      });
      await expect(language).toHaveText("Как у агента");
      await expect(permission).toHaveText("Как у агента");
      await expect(language).toHaveAccessibleDescription(
        "adehq язык не задаёт, решают настройки самого Claude Code.",
      );
      await permission.evaluate((element) =>
        element.scrollIntoView({ block: "end" }),
      );
      await expect(language).toBeInViewport();
      await expect(permission).toBeInViewport();
      await screen(startPage, "start-fields", width);
      await startPage.close();

      for (const state of ["working", "file-unavailable", "movable"] as const) {
        const page = await context.newPage();
        const { header, menu, showMenu } = await openRoleMenu(
          page,
          state,
          state === "working",
        );
        if (state === "working") {
          const mark = header.getByText("Права как у агента", { exact: true });
          const details = header.getByRole("button", {
            name: "Об агенте",
            exact: true,
          });
          if (width === 800) await details.click();
          await expect(mark).toBeVisible();
          await screen(page, "permission-badge", width);
          if (width === 800) await details.click();
        }
        await showMenu();
        const row = menu.getByRole("button", { name: replace, exact: true });
        await expect(row).toBeVisible();
        const transfer = menu.getByRole("button", { name: move, exact: true });
        await expect(transfer).toHaveCount(state === "movable" ? 1 : 0);
        if (state === "file-unavailable")
          await expect(
            row
              .locator("..")
              .getByText("Файл сессии недоступен.", { exact: true }),
          ).toBeVisible();
        await row.scrollIntoViewIfNeeded();
        await screen(page, `menu-${state}`, width);
        await (state === "movable" ? transfer : row).click();
        await expect(
          header.getByRole("form", {
            name:
              state === "movable"
                ? "Перенести на другой аккаунт"
                : "Заменить агента",
            exact: true,
          }),
        ).toBeVisible();
        await screen(page, `after-${state}`, width);
        await page.close();
      }
    } finally {
      await context.close();
    }
  });
}
