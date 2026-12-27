import { expect, test, type Page } from "@playwright/test";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  singleId,
} from "./support/control-core";

const programs = [
  { client: "claude_code", program: "claude", name: "Claude Code" },
  { client: "codex", program: "codex", name: "Codex" },
  { client: "qwen_code", program: "qwen", name: "Qwen Code" },
  { client: "antigravity", program: "agy", name: "Antigravity" },
  { client: "open_code2", program: "opencode2", name: "OpenCode 2" },
] as const;

async function openMenu(
  page: Page,
  options: {
    width?: number;
    language?: "en" | "ru";
    missingAccount?: boolean;
    missingProgram?: boolean;
    key?: boolean;
  } = {},
) {
  const language = options.language ?? "en";
  await page.setViewportSize({ width: options.width ?? 390, height: 844 });
  await page.addInitScript(
    (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
    language,
  );
  await addControlCore(page, {
    terminalAgentLaunch: true,
    available: false,
    approvals: [],
    consents: [],
    sessions: [],
    roles: [],
    terminals: [],
    accounts: programs
      .filter(
        ({ client }) => !options.missingAccount || client !== "open_code2",
      )
      .map(({ client, name }, index) => ({
        ...accounts[0]!,
        id: `01a254bc-f780-7004-8004-5eed0000100${index}`,
        client,
        label: `${name} test account`,
        is_default: true,
        overage: client === "antigravity" ? "possible" : "none",
        sign_in: {
          ...accounts[0]!.sign_in,
          method:
            client === "codex" ? (options.key ? "apiKey" : "chatgpt") : null,
        },
      })),
    clients: programs.map(({ client, program }) => ({
      client,
      installed: !options.missingProgram || client !== "qwen_code",
      program:
        options.missingProgram && client === "qwen_code"
          ? null
          : `/fixture/bin/${program}`,
      version: null,
      home_variable: null,
      default_home: `/fixture/${program}`,
      multi_account: client !== "antigravity",
      checked_at: ago(0),
    })),
  });
  await page.goto(`/?project=${singleId}&tab=terminals`);
  const title =
    language === "en" ? "Terminal with an agent" : "Терминал с агентом";
  await page.getByRole("button", { name: title }).click();
  return page.getByRole("group", { name: title });
}

test("the five agent launch rows fit on a phone", async ({ page }) => {
  const menu = await openMenu(page);
  await expect(
    menu.getByRole("button", { name: "Start OpenCode 2 as a separate agent" }),
  ).toBeVisible();
  for (const { name } of programs) {
    await expect(
      menu.getByRole("button", {
        name: `Start ${name} as a separate agent`,
        exact: true,
      }),
    ).toBeInViewport({ ratio: 1 });
  }
  await expect(
    menu.getByRole("button", { name: "Build a team", exact: true }),
  ).toBeInViewport({ ratio: 1 });
});

const launchButton = (name: string) => `Start ${name} as a separate agent`;
const creates = async (page: Page) =>
  (await controlRequests(page)).filter(
    (request) => request.op === "terminal.create",
  );

test("the terminal menu keeps missing programs and points OpenCode to its account setup", async ({
  page,
}) => {
  const menu = await openMenu(page, {
    width: 1200,
    missingAccount: true,
    missingProgram: true,
  });
  const qwen = menu.getByRole("button", {
    name: launchButton("Qwen Code"),
    exact: true,
  });
  await expect(qwen).toBeDisabled();
  await expect(qwen).toHaveAccessibleDescription(/not installed/i);
  const openCode = menu.getByRole("button", {
    name: launchButton("OpenCode 2"),
    exact: true,
  });
  await expect(openCode).toHaveAccessibleDescription("No account in adehq");
  await openCode.click();
  await expect(page).toHaveURL(/[?&]settings=accounts/);
  expect(await creates(page)).toEqual([]);
});

test("a checked key asks again and a possible overage starts the named account", async ({
  page,
}) => {
  const menu = await openMenu(page, { width: 1200, key: true });
  await menu
    .getByRole("button", { name: launchButton("Codex"), exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Codex" });
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  expect(await creates(page)).toEqual([]);
  await dialog
    .getByRole("button", { name: launchButton("Codex"), exact: true })
    .click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: {
            client: "codex",
            account_id: "01a254bc-f780-7004-8004-5eed00001001",
          },
        },
      },
    ]);
  await page.getByRole("button", { name: "Terminal with an agent" }).click();
  const antigravity = menu.getByRole("button", {
    name: launchButton("Antigravity"),
    exact: true,
  });
  await expect(antigravity).toHaveAccessibleDescription(/may cost extra/);
  await antigravity.click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      { args: { agent: { client: "codex" } } },
      {
        args: {
          agent: {
            client: "antigravity",
            account_id: "01a254bc-f780-7004-8004-5eed00001003",
          },
        },
      },
    ]);
});

test("the OpenCode tab waits for the person's model", async ({ page }) => {
  const menu = await openMenu(page, { width: 1200 });
  await menu
    .getByRole("button", { name: launchButton("OpenCode 2"), exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "OpenCode 2" });
  const start = dialog.getByRole("button", {
    name: launchButton("OpenCode 2"),
    exact: true,
  });
  await expect(start).toBeDisabled();
  await dialog.getByRole("combobox", { name: "Model", exact: true }).click();
  await dialog.getByRole("option", { name: "fixture/model" }).click();
  await start.click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: {
            client: "open_code2",
            account_id: "01a254bc-f780-7004-8004-5eed00001004",
            model: "fixture/model",
          },
        },
      },
    ]);
});

for (const language of ["ru", "en"] as const) {
  test(`capture ADE-1003 menus in ${language}`, async ({
    browser,
    baseURL,
  }, info) => {
    test.setTimeout(120_000);
    const team = language === "ru" ? "Собрать команду" : "Build a team";
    for (const width of [390, 1024, 1200, 1440]) {
      for (const missingAccount of [false, true]) {
        const page = await browser.newPage({ baseURL, colorScheme: "dark" });
        try {
          const menu = await openMenu(page, {
            width,
            language,
            missingAccount,
          });
          const openCode = menu.getByRole("button", {
            name:
              language === "ru"
                ? "Запустить OpenCode 2 отдельно от агента проекта"
                : launchButton("OpenCode 2"),
            exact: true,
          });
          if (missingAccount)
            await expect(openCode).toHaveAccessibleDescription(
              language === "ru"
                ? "Нет аккаунта в adehq"
                : "No account in adehq",
            );
          else await expect(openCode).toBeEnabled();
          const choices = menu.locator(":scope > button");
          await expect(choices).toHaveCount(6);
          for (const choice of await choices.all())
            await expect(choice).toBeInViewport({ ratio: 1 });
          await page.screenshot({
            path: info.outputPath(
              `ade-1003-${language}-${width}-${missingAccount ? "missing-account" : "five-accounts"}.png`,
            ),
          });
          if (width === 390 && missingAccount) {
            await openCode.click();
            await expect(page).toHaveURL(/[?&]settings=accounts/);
            await page.screenshot({
              path: info.outputPath(
                `ade-1003-${language}-account-settings.png`,
              ),
            });
          } else if (width === 1200 && !missingAccount) {
            await menu.getByRole("button", { name: team, exact: true }).click();
            const confirm = page.locator(".core-confirm");
            await expect(confirm).toBeVisible();
            await page.screenshot({
              path: info.outputPath(
                `ade-1003-${language}-team-confirmation.png`,
              ),
            });
            await confirm.getByRole("button").first().click();
            await expect(confirm).toHaveCount(0);
            await page.screenshot({
              path: info.outputPath(`ade-1003-${language}-team-enabled.png`),
            });
          }
        } finally {
          await page.close();
        }
      }
    }
  });
}

for (const refused of [false, true]) {
  test(`capture ADE-1003 OpenCode launch ${refused ? "refusal" : "success"}`, async ({
    page,
  }, info) => {
    const menu = await openMenu(page, { width: 1200 });
    await page.evaluate((failed) => {
      Object.assign(window, { ADE_TERMINAL_AGENT_HOLD: true });
      if (failed) Object.assign(window, { ADE_TERMINAL_AGENT_REFUSED: true });
    }, refused);
    const label = launchButton("OpenCode 2");
    await menu.getByRole("button", { name: label, exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "OpenCode 2" });
    await expect(dialog).toBeVisible();
    if (!refused)
      await page.screenshot({
        path: info.outputPath("ade-1003-model-choice.png"),
      });
    await dialog.getByRole("combobox", { name: "Model", exact: true }).click();
    await dialog.getByRole("option", { name: "fixture/model" }).click();
    await dialog.getByRole("button", { name: label, exact: true }).click();
    await expect(
      dialog.getByText("Starting agent…", { exact: true }),
    ).toBeVisible();
    if (!refused)
      await page.screenshot({
        path: info.outputPath("ade-1003-launching.png"),
      });
    await page.evaluate(() =>
      window.dispatchEvent(new Event("ade-fixture-terminal-release")),
    );
    if (refused)
      await expect(dialog.getByRole("alert").first()).toContainText(/limit/i);
    else await expect(dialog).toBeHidden();
    await page.screenshot({
      path: info.outputPath(
        `ade-1003-launch-${refused ? "refused" : "started"}.png`,
      ),
    });
  });
}
