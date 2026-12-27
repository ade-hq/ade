import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  changeTeam,
  controlRequests,
  publishTerminal,
  singleId,
  terminals,
} from "./support/control-core";

const programs = [
  { client: "claude_code", program: "claude", name: "Claude Code" },
  { client: "codex", program: "codex", name: "Codex" },
  { client: "qwen_code", program: "qwen", name: "Qwen Code" },
  { client: "antigravity", program: "agy", name: "Antigravity" },
  { client: "open_code2", program: "opencode2", name: "OpenCode 2" },
] as const;

const codexAccount = "01a254bc-f780-7004-8004-5eed00001001";
const openCodeAccount = "01a254bc-f780-7004-8004-5eed00001004";
const stoppedTab: Common_Terminal = {
  ...terminals[1]!,
  agent: undefined,
  agent_tab: true,
  title: "Research tab",
  title_user: "Research tab",
  shell: { program: "/fixture/bin/codex", args: [] },
  accounts: [
    { account_id: codexAccount, client: "codex", resolved_by: "explicit" },
  ],
  state: "exited",
};
const otherTab: Common_Terminal = {
  ...stoppedTab,
  id: terminals[0]!.id,
  agent_tab: undefined,
  title: "Other tab",
  title_user: "Other tab",
  shell: { program: "/bin/sh", args: [] },
  accounts: [],
  state: "running",
};

async function openMenu(
  page: Page,
  options: {
    width?: number;
    height?: number;
    language?: "en" | "ru";
    missingAccount?: boolean;
    missingProgram?: true | "codex";
    openCodePending?: boolean;
    openCodeVersion?: "unsupported" | "unknown";
    key?: boolean;
    claudeKey?: boolean;
    claudeUnknown?: boolean;
    codexOverage?: "possible" | "unknown";
    codexPayerUnknown?: boolean;
    qwenKey?: boolean;
    accountless?: boolean;
    longAccount?: boolean;
    overview?: boolean;
    restart?: boolean;
    extraTab?: boolean;
    holdRestartTerms?: boolean;
    restartReply?: "refuse_once" | "hold";
  } = {},
) {
  const language = options.language ?? "en";
  const missingClient =
    options.missingProgram === true ? "qwen_code" : options.missingProgram;
  await page.setViewportSize({
    width: options.width ?? 390,
    height: options.height ?? 844,
  });
  await page.addInitScript(
    (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
    language,
  );
  await addControlCore(page, {
    terminalAgentLaunch: true,
    holdTerminalRestartTerms: options.holdRestartTerms,
    terminalRestartReply: options.restartReply,
    available: false,
    approvals: [],
    consents: [],
    sessions: [],
    roles: [],
    terminals: options.restart
      ? [stoppedTab, ...(options.extraTab ? [otherTab] : [])]
      : [],
    accounts: programs
      .filter(
        ({ client }) =>
          (!options.missingAccount || client !== "open_code2") &&
          (!options.accountless || client === "open_code2"),
      )
      .map(({ client, name }, index) => ({
        ...accounts[0]!,
        id: `01a254bc-f780-7004-8004-5eed0000100${index}`,
        client,
        label:
          options.longAccount && client === "antigravity"
            ? `${name}${"LongAccount".repeat(20)}`
            : `${name} test account`,
        is_default: true,
        kind:
          (client === "claude_code" && options.claudeKey) ||
          (client === "qwen_code" && options.qwenKey)
            ? "api_key"
            : "subscription",
        overage:
          client === "antigravity"
            ? "possible"
            : client === "codex"
              ? (options.codexOverage ?? "none")
              : "none",
        sign_in: {
          ...accounts[0]!.sign_in,
          method:
            client === "claude_code"
              ? options.claudeKey
                ? "apiKey"
                : options.claudeUnknown
                  ? null
                  : "claude.ai"
              : client === "codex"
                ? options.key
                  ? "apiKey"
                  : options.codexPayerUnknown
                    ? null
                    : "chatgpt"
                : client === "qwen_code" && options.qwenKey
                  ? "apiKey"
                  : null,
        },
      })),
    clients: programs.map(({ client, program }) => ({
      client,
      installed:
        client !== missingClient &&
        !(
          client === "open_code2" &&
          (options.openCodePending || options.openCodeVersion)
        ),
      program:
        client === missingClient ||
        (client === "open_code2" && options.openCodePending)
          ? null
          : `/fixture/bin/${program}`,
      version:
        client === "open_code2" && options.openCodeVersion === "unsupported"
          ? "1.4.0"
          : null,
      ...(client === "open_code2" && options.openCodePending
        ? { launch_available: false }
        : {}),
      ...(client === "open_code2" && options.openCodeVersion
        ? ({
            launch_version_status: options.openCodeVersion,
            local_server: {
              platform: "linux",
              qualified: true,
              versions: "2.5.1",
            },
          } as const)
        : {}),
      home_variable: null,
      default_home: `/fixture/${program}`,
      multi_account: client !== "antigravity",
      checked_at: ago(0),
    })),
  });
  await page.goto(
    `/?project=${singleId}&tab=${options.overview ? "overview" : "terminals"}${options.restart ? `&terminal=${stoppedTab.id}` : ""}`,
  );
  const title =
    language === "en" ? "Terminal with an agent" : "Терминал с агентом";
  if (!options.overview)
    await page.getByRole("button", { name: title }).click();
  return page.getByRole("group", { name: title });
}

test("@webkit the five agent launch rows fit on a phone", async ({ page }) => {
  const menu = await openMenu(page);
  await expect(menu.getByRole("heading")).toHaveText(
    "Start as a separate agent",
  );
  await expect(
    menu.getByRole("button", { name: "Start OpenCode 2 as a separate agent" }),
  ).toBeVisible();
  for (const { name } of programs) {
    const row = menu.getByRole("button", {
      name: `Start ${name} as a separate agent`,
      exact: true,
    });
    await expect(row).toBeInViewport({ ratio: 1 });
    await expect(row.getByText(name, { exact: true })).toBeVisible();
  }
  await expect(
    menu.getByRole("button", { name: "Build a team", exact: true }),
  ).toBeInViewport({ ratio: 1 });

  await page.setViewportSize({ width: 390, height: 380 });
  await expect
    .poll(() =>
      menu.evaluate((list) => {
        const box = list.getBoundingClientRect();
        return (
          box.top >= 0 &&
          box.bottom <= innerHeight &&
          list.scrollHeight > list.clientHeight &&
          getComputedStyle(list).touchAction === "pan-y"
        );
      }),
    )
    .toBe(true);
  const team = menu.getByRole("button", { name: "Build a team", exact: true });
  await team.scrollIntoViewIfNeeded();
  await expect(team).toBeInViewport({ ratio: 1 });
  await expect
    .poll(() => menu.evaluate((list) => list.scrollTop))
    .toBeGreaterThan(0);
});

const launchButton = (name: string) => `Start ${name} as a separate agent`;
async function moneyBelowAccount(account: Locator, money: Locator) {
  await expect(account).toBeVisible();
  await expect(money).toBeVisible();
  await expect
    .poll(async () => {
      const [a, m] = await Promise.all([
        account.boundingBox(),
        money.boundingBox(),
      ]);
      return a !== null && m !== null && m.y >= a.y + a.height - 1;
    })
    .toBe(true);
}

const creates = async (page: Page) =>
  (await controlRequests(page)).filter(
    (request) => request.op === "terminal.create",
  );

const restarts = async (page: Page) =>
  (await controlRequests(page)).filter(
    (request) => request.op === "terminal.respawn",
  );

async function openCodexFromPalette(page: Page) {
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("combobox").fill("Start Codex");
  await palette
    .getByRole("option", { name: "Start Codex", exact: true })
    .click();
}

async function startAgainFromTab(page: Page) {
  await page.keyboard.press("Escape");
  await page
    .locator(".terminal-standalone-menu")
    .getByRole("button", { name: "More actions", exact: true })
    .click();
  await page.getByRole("button", { name: "Start again", exact: true }).click();
}

for (const [language, notInstalled, addAccount] of [
  ["en", /not installed/i, "No account in adehq. Add one"],
  ["ru", /не установлен/i, "Нет аккаунта в adehq. Добавить"],
] as const) {
  test(
    `the terminal menu keeps missing programs and points OpenCode to its account setup in ${language}`,
    { tag: ["@chromium", "@nightly-webkit"] },
    async ({ page }) => {
      const menu = await openMenu(page, {
        width: 1200,
        language,
        missingAccount: true,
        missingProgram: true,
      });
      const label = (name: string) =>
        language === "ru"
          ? `Запустить ${name} отдельно от агента проекта`
          : launchButton(name);
      const qwen = menu.getByRole("button", {
        name: label("Qwen Code"),
        exact: true,
      });
      await expect(qwen).toBeDisabled();
      await expect(qwen).toHaveAccessibleDescription(notInstalled);
      const openCode = menu.getByRole("button", {
        name: label("OpenCode 2"),
        exact: true,
      });
      await expect(openCode).toHaveAccessibleDescription(addAccount);
      await openCode.click();
      await expect(page).toHaveURL(/[?&]settings=accounts/);
      expect(await creates(page)).toEqual([]);
    },
  );
}

test(
  "a checked key asks again and a possible overage starts the named account",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const menu = await openMenu(page, { width: 1200, key: true });
    const codex = menu.getByRole("button", {
      name: launchButton("Codex"),
      exact: true,
    });
    await moneyBelowAccount(
      codex.getByText(/Codex test account.*default/),
      codex.getByText(/work costs money/),
    );
    await codex.click();
    const dialog = page.getByRole("dialog", {
      name: `${launchButton("Codex")}?`,
    });
    await moneyBelowAccount(
      dialog.getByText(/Codex test account.*default/),
      dialog.getByText(/work costs money/),
    );
    expect(await creates(page)).toEqual([]);
    await dialog
      .getByRole("button", { name: "Start Codex", exact: true })
      .click();
    await expect
      .poll(() => creates(page))
      .toMatchObject([
        {
          args: {
            agent: {
              client: "codex",
              account_id: codexAccount,
            },
          },
        },
      ]);
    await expect(dialog).toBeHidden();
    await page.getByRole("button", { name: "Terminal with an agent" }).click();
    const antigravity = menu.getByRole("button", {
      name: launchButton("Antigravity"),
      exact: true,
    });
    await expect(antigravity).toHaveAccessibleDescription(/may cost extra/);
    await moneyBelowAccount(
      antigravity.getByText(/Antigravity test account.*default/),
      antigravity.getByText(/may cost extra/),
    );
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
  },
);

test("each press on the same paid row needs its own confirmation", async ({
  page,
}) => {
  const menu = await openMenu(page, { width: 1200, key: true });
  const row = menu.getByRole("button", {
    name: launchButton("Codex"),
    exact: true,
  });
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  for (const existing of [0, 1]) {
    if (existing)
      await page
        .getByRole("button", { name: "Terminal with an agent" })
        .click();
    await row.click();
    await expect(
      dialog.getByRole("button", { name: "Cancel", exact: true }),
    ).toBeFocused();
    expect(await creates(page)).toHaveLength(existing);
    await dialog
      .getByRole("button", { name: "Start Codex", exact: true })
      .click();
    await expect(
      page.getByRole("tablist", { name: "Active terminal" }).getByRole("tab"),
    ).toHaveCount(existing + 1);
    await expect(dialog).toBeHidden();
  }
  expect(await creates(page)).toMatchObject(
    [1, 2].map(() => ({
      args: {
        agent: {
          client: "codex",
          account_id: codexAccount,
          terms: { payer: "key", overage: "none" },
        },
      },
    })),
  );
});

for (const [language, pending] of [
  ["en", "Account setup is pending qualification."],
  ["ru", "Настройка аккаунтов станет доступна после проверки."],
] as const) {
  test(`OpenCode stays disabled without platform qualification in ${language}`, async ({
    page,
  }) => {
    const menu = await openMenu(page, {
      language,
      openCodePending: true,
      missingAccount: true,
    });
    const row = menu.getByRole("button", {
      name:
        language === "en"
          ? launchButton("OpenCode 2")
          : "Запустить OpenCode 2 отдельно от агента проекта",
      exact: true,
    });
    await expect(row).toBeVisible();
    await expect(row).toBeDisabled();
    await expect(row).toHaveAccessibleDescription(pending);
  });
}

for (const [version, hint] of [
  ["unsupported", "OpenCode 1.4.0 is installed. Requires 2.5.1."],
  ["unknown", "OpenCode did not report its version. Requires 2.5.1."],
] as const) {
  test(`the OpenCode alias shows its ${version} version status even when it is not installed`, async ({
    page,
  }) => {
    const menu = await openMenu(page, { openCodeVersion: version });
    const row = menu.getByRole("button", {
      name: launchButton("OpenCode 2"),
      exact: true,
    });
    await expect(row).toBeDisabled();
    await expect(row).toHaveAccessibleDescription(hint);
  });
}

test("Build a team is the last menu row and leaves the team menu after switching", async ({
  page,
}) => {
  const menu = await openMenu(page, { width: 1200 });
  await expect(menu.locator(":scope > button").last()).toHaveAccessibleName(
    "Build a team",
  );
  await menu.getByRole("button", { name: "Build a team", exact: true }).click();
  const change = page.getByRole("group", { name: "Switch to team mode?" });
  await change
    .getByRole("button", { name: "Switch to team mode", exact: true })
    .click();
  await expect
    .poll(() => controlRequests(page))
    .toContainEqual({
      op: "settings.set",
      args: { id: "agent_mode", value: "team", project_id: singleId },
    });
  await page.getByRole("tab", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Terminal with an agent" }).click();
  await expect(menu.getByRole("heading")).toHaveText("Start a separate agent");
  await expect(menu.getByRole("button", { name: "Build a team" })).toHaveCount(
    0,
  );
});

const launchRows = [
  ...programs.map((program) => ({ program, kind: "default account" as const })),
  ...programs
    .filter(
      ({ client }) =>
        client === "claude_code" ||
        client === "codex" ||
        client === "qwen_code",
    )
    .map((program) => ({ program, kind: "paid key" as const })),
  { program: programs[0], kind: "unknown payer" as const },
  ...programs
    .filter(({ client }) => client !== "open_code2")
    .map((program) => ({ program, kind: "no account" as const })),
];

for (const { program, kind } of launchRows) {
  for (const width of [390, 1200]) {
    test(`one menu press starts one tab for ${program.name}, ${kind}, at ${width} px`, async ({
      page,
    }) => {
      const { client, name } = program;
      const menu = await openMenu(page, {
        width,
        accountless: kind === "no account",
        claudeKey: kind === "paid key" && client === "claude_code",
        claudeUnknown: kind === "unknown payer",
        key: kind === "paid key" && client === "codex",
        qwenKey: kind === "paid key" && client === "qwen_code",
      });
      const row = menu.getByRole("button", {
        name: launchButton(name),
        exact: true,
      });
      if (kind === "no account")
        await expect(row).toHaveAccessibleDescription(
          "No account. The program will use the folder from your environment.",
        );
      else if (client === "antigravity")
        await expect(row).toHaveAccessibleDescription(/may cost extra/);
      else if (kind === "unknown payer")
        await expect(row).toHaveAccessibleDescription(/may cost money/);

      const tabs = page.getByRole("tablist", { name: "Active terminal" });
      await expect(tabs.getByRole("tab")).toHaveCount(0);
      expect(await creates(page)).toEqual([]);
      await row.click();

      const dialog = page.getByRole("dialog", {
        name: `${launchButton(name)}?`,
      });
      const model = client === "open_code2" ? "fixture/model" : undefined;
      if (model || kind === "paid key") {
        await expect(dialog).toBeVisible();
        expect(await creates(page)).toEqual([]);
        if (model)
          await dialog.getByRole("textbox", { name: "Model ID" }).fill(model);
        await dialog
          .getByRole("button", { name: `Start ${name}`, exact: true })
          .click();
      }

      const payer =
        kind === "paid key"
          ? "key"
          : kind !== "unknown payer" &&
              (client === "claude_code" ||
                client === "codex" ||
                client === "qwen_code")
            ? "subscription"
            : "unknown";
      const expected =
        kind === "no account"
          ? { shell: { program: program.program, args: [] } }
          : {
              agent: {
                client,
                account_id: `01a254bc-f780-7004-8004-5eed0000100${programs.indexOf(program)}`,
                terms: {
                  payer,
                  overage: client === "antigravity" ? "possible" : "none",
                },
                ...(model ? { model } : {}),
              },
            };
      await expect(tabs.getByRole("tab")).toHaveCount(1);
      await expect(
        tabs.getByRole("tab", { name: `${name} · 1`, exact: true }),
      ).toHaveAttribute("data-state", "running");
      const requests = await creates(page);
      expect(requests).toMatchObject([{ args: expected }]);
      if (kind === "no account")
        expect(requests[0]?.args).not.toHaveProperty("agent");
      await expect(dialog).toBeHidden();
    });
  }
}

test("@webkit the Russian paid launch leaves the money sentence below the account on a phone", async ({
  page,
}) => {
  const menu = await openMenu(page, { language: "ru", key: true });
  await expect(menu.getByRole("heading")).toHaveText(
    "Запустить отдельно от агента проекта",
  );
  const label = "Запустить Codex отдельно от агента проекта";
  const codex = menu.getByRole("button", { name: label, exact: true });
  const account = /Codex test account.*по умолчанию/;
  const money = /Аккаунт платный/;
  await moneyBelowAccount(codex.getByText(account), codex.getByText(money));
  await codex.click();

  const dialog = page.getByRole("dialog", { name: `${label}?` });
  await moneyBelowAccount(dialog.getByText(account), dialog.getByText(money));
  await expect(
    dialog.getByRole("button", { name: "Запустить Codex", exact: true }),
  ).toBeEnabled();
  expect(await creates(page)).toEqual([]);
});

test("Enter cancels a fresh paid key launch and returns focus to the terminal menu trigger", async ({
  page,
}) => {
  const menu = await openMenu(page, { language: "ru", key: true });
  const label = "Запустить Codex отдельно от агента проекта";
  await menu.getByRole("button", { name: label, exact: true }).click();
  const dialog = page.getByRole("dialog", { name: `${label}?` });
  const cancel = dialog.getByRole("button", { name: "Отмена", exact: true });
  await expect(cancel).toBeFocused();

  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(
    page.getByRole("button", { name: "Терминал с агентом", exact: true }),
  ).toBeFocused();
  expect(await creates(page)).toEqual([]);
});

test("a fresh Qwen Code key requires consent", async ({ page }) => {
  const menu = await openMenu(page, { qwenKey: true });
  await menu
    .getByRole("button", { name: launchButton("Qwen Code"), exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Qwen Code")}?`,
  });
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  expect(await creates(page)).toEqual([]);
  await dialog
    .getByRole("button", { name: "Start Qwen Code", exact: true })
    .click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      { args: { agent: { client: "qwen_code", terms: { payer: "key" } } } },
    ]);
  await expect(dialog).toBeHidden();
});

test("the Overview palette asks before starting Codex on a paid key", async ({
  page,
}) => {
  await openMenu(page, { width: 1200, key: true, overview: true });
  await openCodexFromPalette(page);
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  expect(await creates(page)).toEqual([]);
});

test("the Overview palette says why a missing client cannot start", async ({
  page,
}) => {
  await openMenu(page, {
    width: 1200,
    overview: true,
    missingProgram: "codex",
  });
  await page.keyboard.press("Control+K");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await palette.getByRole("combobox").fill("Start Codex");
  const row = palette.getByRole("option", { name: "Start Codex", exact: true });
  await expect(row).toBeDisabled();
  await expect(row).toHaveAccessibleDescription(/not installed/i);
  await expect(
    page.getByRole("tab", { name: "Overview", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  expect(await creates(page)).toEqual([]);
});

test("the Overview palette shows possible extra charges even with no past sessions", async ({
  page,
}) => {
  await openMenu(page, {
    width: 1200,
    overview: true,
    codexOverage: "possible",
  });
  await openCodexFromPalette(page);

  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  await expect(
    dialog.getByText("Use beyond the plan may cost extra."),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  expect(await creates(page)).toEqual([]);
  await dialog
    .getByRole("button", { name: "Start Codex", exact: true })
    .click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: {
            account_id: codexAccount,
            terms: { payer: "subscription", overage: "possible" },
          },
        },
      },
    ]);
  await expect(dialog).toBeHidden();
});

test("the Overview palette starts a subscription without a question when there is no cost line", async ({
  page,
}) => {
  await openMenu(page, { width: 1200, overview: true });
  await openCodexFromPalette(page);
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: {
            account_id: codexAccount,
            terms: { payer: "subscription", overage: "none" },
          },
        },
      },
    ]);
  await expect(page.getByRole("dialog", { name: /Codex/ })).toBeHidden();
});

test("a changed payer asks again for the same named account", async ({
  page,
}) => {
  const menu = await openMenu(page, { width: 1200 });
  const row = menu.getByRole("button", {
    name: launchButton("Codex"),
    exact: true,
  });
  await expect(row).toHaveAccessibleDescription(/Codex test account.*default/);
  await page.evaluate(() =>
    Object.assign(window, { ADE_TERMINAL_AGENT_TERMS_KEY: true }),
  );
  await row.click();
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  await expect(dialog.getByText(/Codex test account.*default/)).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  expect(await creates(page)).toMatchObject([
    {
      args: {
        agent: { account_id: codexAccount, terms: { payer: "subscription" } },
      },
    },
  ]);
  await dialog
    .getByRole("button", { name: "Start Codex", exact: true })
    .click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: { account_id: codexAccount, terms: { payer: "subscription" } },
        },
      },
      {
        args: { agent: { account_id: codexAccount, terms: { payer: "key" } } },
      },
    ]);
  await expect(dialog).toBeHidden();
});

for (const width of [390, 1200]) {
  test(`a long account name wraps inside the terminal menu at ${width} px`, async ({
    page,
  }) => {
    const menu = await openMenu(page, { width, longAccount: true });
    const row = menu.getByRole("button", {
      name: launchButton("Antigravity"),
      exact: true,
    });
    const label = row.locator(".terminal-launch-hint");
    await expect(label).toHaveText(
      `“Antigravity${"LongAccount".repeat(20)}”, default`,
    );
    expect(
      await label.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
  });

  test(`history navigation cancels the paid key question at ${width} px`, async ({
    page,
  }) => {
    await openMenu(page, { width, key: true });
    const paid = page.getByRole("button", {
      name: launchButton("Codex"),
      exact: true,
    });
    const menu = page.getByRole("button", {
      name: "Terminal with an agent",
      exact: true,
    });
    const question = page.getByRole("dialog", {
      name: `${launchButton("Codex")}?`,
    });
    // Keep the terminal page mounted on both history entries.
    await page.evaluate(() => {
      const url = new URL(location.href);
      url.searchParams.set("terminal", "01a254bc-f780-7002-8002-5eed00000004");
      history.pushState(history.state, "", url);
    });
    await paid.click();
    await expect(
      question.getByRole("button", { name: "Cancel", exact: true }),
    ).toBeFocused();

    await page.goBack();
    await expect(page).not.toHaveURL(/[?&]terminal=/);
    await expect(question).toBeHidden();
    await menu.click();
    await paid.click();
    await expect(question).toBeVisible();

    await page.goForward();
    await expect(page).toHaveURL(/[?&]terminal=/);
    await expect(question).toBeHidden();
    await page.keyboard.press("Enter");
    expect(await creates(page)).toEqual([]);
  });
}

test("the OpenCode tab waits for the person's model", async ({ page }) => {
  const menu = await openMenu(page, { width: 1200 });
  await menu
    .getByRole("button", { name: launchButton("OpenCode 2"), exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("OpenCode 2")}?`,
  });
  const start = dialog.getByRole("button", {
    name: "Start OpenCode 2",
    exact: true,
  });
  await expect(dialog.getByText("This account may cost money.")).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  await expect(start).toBeDisabled();
  await expect
    .poll(() => controlRequests(page))
    .toContainEqual(
      expect.objectContaining({
        op: "account.model_options",
        args: expect.objectContaining({
          client: "open_code2",
          account_id: openCodeAccount,
          project_id: singleId,
        }),
      }),
    );
  const model = dialog.getByRole("textbox", {
    name: "Model ID",
    exact: true,
  });
  await model.fill("no-provider");
  await expect(start).toBeDisabled();
  expect(await creates(page)).toEqual([]);
  await model.fill("fixture/model");
  await start.click();
  await expect
    .poll(() => creates(page))
    .toMatchObject([
      {
        args: {
          agent: {
            client: "open_code2",
            account_id: openCodeAccount,
            model: "fixture/model",
          },
        },
      },
    ]);
});

for (const { label, fixture, payer, overage, cost } of [
  {
    label: "possible extra charges",
    fixture: { codexOverage: "possible" },
    payer: "subscription",
    overage: "possible",
    cost: "Use beyond the plan may cost extra.",
  },
  {
    label: "an unknown payer",
    fixture: { codexPayerUnknown: true },
    payer: "unknown",
    overage: "none",
    cost: "This account may cost money.",
  },
] as const) {
  test(`a terminal restart asks when the account has ${label}`, async ({
    page,
  }) => {
    await openMenu(page, { width: 1200, restart: true, ...fixture });
    await startAgainFromTab(page);

    const dialog = page.getByRole("dialog", {
      name: `${launchButton("Codex")}?`,
    });
    await expect(dialog.getByText(cost)).toBeVisible();
    await expect(
      dialog.getByRole("button", { name: "Cancel", exact: true }),
    ).toBeFocused();
    expect(await restarts(page)).toEqual([]);
    await dialog
      .getByRole("button", { name: "Start again", exact: true })
      .click();
    await expect
      .poll(() => restarts(page))
      .toMatchObject([
        {
          args: { terminal_id: stoppedTab.id, agent_terms: { payer, overage } },
        },
      ]);
    await expect(dialog).toBeHidden();
  });
}

test("a terminal subscription restarts without a question when there is no cost line", async ({
  page,
}) => {
  await openMenu(page, { width: 1200, restart: true });
  await startAgainFromTab(page);
  await expect
    .poll(() => restarts(page))
    .toMatchObject([
      {
        args: {
          terminal_id: stoppedTab.id,
          agent_terms: { payer: "subscription", overage: "none" },
        },
      },
    ]);
  await expect(page.getByRole("dialog", { name: /Codex/ })).toBeHidden();
});

test("Enter cancels a paid terminal restart and returns focus to the tab actions", async ({
  page,
}) => {
  await openMenu(page, { width: 1200, key: true, restart: true });
  await page.keyboard.press("Escape");
  const actions = page
    .locator(".terminal-standalone-menu")
    .getByRole("button", { name: "More actions", exact: true });
  await actions.click();
  await page.getByRole("button", { name: "Start again", exact: true }).click();

  const dialog = page.getByRole("dialog", { name: "Codex" });
  const cancel = dialog.getByRole("button", { name: "Cancel", exact: true });
  await expect(cancel).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog).toBeHidden();
  await expect(actions).toBeFocused();
  expect(await controlRequests(page)).not.toContainEqual(
    expect.objectContaining({ op: "terminal.respawn" }),
  );
});

for (const width of [390, 1200]) {
  test(`a late restart answer cannot open a question over another terminal at ${width} px`, async ({
    page,
  }) => {
    await openMenu(page, {
      width,
      restart: true,
      key: true,
      extraTab: true,
      holdRestartTerms: true,
    });
    await startAgainFromTab(page);
    await expect
      .poll(() => controlRequests(page))
      .toContainEqual(
        expect.objectContaining({
          op: "account.resolve",
          args: expect.objectContaining({
            account_id: codexAccount,
            terminal_cwd: { kind: "path", path: stoppedTab.cwd },
          }),
        }),
      );
    const other = page.locator(`[role="tab"][data-terminal="${otherTab.id}"]`);
    await other.click();
    await expect(other).toHaveAttribute("aria-selected", "true");
    await page.evaluate(() =>
      window.dispatchEvent(new Event("ade-fixture-restart-terms")),
    );
    await expect(
      page.getByRole("button", { name: "New terminal", exact: true }),
    ).toBeEnabled();
    await expect(
      page.getByRole("dialog", { name: `${launchButton("Codex")}?` }),
    ).toBeHidden();
    expect(await restarts(page)).toEqual([]);
  });
}

for (const change of ["closed", "restarted"] as const) {
  test(`a paid restart question closes if its terminal is ${change} elsewhere`, async ({
    page,
  }) => {
    await openMenu(page, { width: 1200, restart: true, key: true });
    await startAgainFromTab(page);
    const dialog = page.getByRole("dialog", {
      name: `${launchButton("Codex")}?`,
    });
    await expect(
      dialog.getByRole("button", { name: "Cancel", exact: true }),
    ).toBeFocused();
    if (change === "closed") {
      await changeTeam(page, { terminalGone: stoppedTab.id });
    } else {
      await publishTerminal(page, {
        ...stoppedTab,
        generation: stoppedTab.generation + 1,
        state: "running",
      });
    }
    await expect(dialog).toBeHidden();
    if (change === "closed")
      await expect(
        page.getByRole("heading", { name: "Project terminals", exact: true }),
      ).toBeFocused();
    expect(await restarts(page)).toEqual([]);
  });
}

test("a changed restart payer requires fresh confirmation before the tab starts", async ({
  page,
}) => {
  await openMenu(page, {
    width: 1200,
    restart: true,
    codexOverage: "possible",
  });
  await startAgainFromTab(page);
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  await expect(
    dialog.getByText("Use beyond the plan may cost extra."),
  ).toBeVisible();
  await page.evaluate(() =>
    Object.assign(window, { ADE_TERMINAL_AGENT_TERMS_KEY: true }),
  );
  await dialog
    .getByRole("button", { name: "Start again", exact: true })
    .click();
  await expect(
    dialog.getByText("Payment terms changed. Check who pays before starting."),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  const tab = page.locator(`[role="tab"][data-terminal="${stoppedTab.id}"]`);
  await expect(tab).toHaveAttribute("data-state", "exited");
  expect(await restarts(page)).toMatchObject([
    {
      args: {
        terminal_id: stoppedTab.id,
        expect_generation: stoppedTab.generation,
        agent_terms: { payer: "subscription", overage: "possible" },
      },
    },
  ]);
  await dialog
    .getByRole("button", { name: "Start again", exact: true })
    .click();
  await expect(tab).toHaveAttribute("data-state", "running");
  expect(await restarts(page)).toMatchObject([
    { args: { agent_terms: { payer: "subscription", overage: "possible" } } },
    {
      args: {
        terminal_id: stoppedTab.id,
        expect_generation: stoppedTab.generation,
        agent_terms: { payer: "key", overage: "none" },
      },
    },
  ]);
  await expect(dialog).toBeHidden();
});

test("a refused paid restart can be confirmed again with the same terms", async ({
  page,
}) => {
  await openMenu(page, {
    width: 1200,
    restart: true,
    key: true,
    restartReply: "refuse_once",
  });
  await startAgainFromTab(page);
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  const start = dialog.getByRole("button", {
    name: "Start again",
    exact: true,
  });
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  await start.click();
  await expect(dialog.getByText(/the account is signed out/i)).toBeVisible();
  expect(await restarts(page)).toHaveLength(1);
  const tab = page.locator(`[role="tab"][data-terminal="${stoppedTab.id}"]`);
  await expect(tab).toHaveAttribute("data-state", "exited");
  await expect(dialog.getByText(/work costs money/)).toBeVisible();
  await start.click();
  await expect.poll(() => restarts(page)).toHaveLength(2);
  expect(await restarts(page)).toMatchObject(
    [1, 2].map(() => ({
      args: {
        terminal_id: stoppedTab.id,
        expect_generation: stoppedTab.generation,
        agent_terms: { payer: "key", overage: "none" },
      },
    })),
  );
  await expect(tab).toHaveAttribute("data-state", "running");
  await expect(dialog).toBeHidden();
});

test("a confirmed paid restart keeps terminal focus when its event comes first", async ({
  page,
}) => {
  await openMenu(page, {
    width: 1200,
    height: 650,
    restart: true,
    key: true,
    restartReply: "hold",
  });
  await startAgainFromTab(page);
  const dialog = page.getByRole("dialog", {
    name: `${launchButton("Codex")}?`,
  });
  await dialog
    .getByRole("button", { name: "Start again", exact: true })
    .click();
  const tab = page.locator(`[role="tab"][data-terminal="${stoppedTab.id}"]`);
  await expect(tab).toHaveAttribute("data-state", "running");
  // The compact header still has an action button after the generation changes.
  await expect(
    page.locator(".terminal-standalone-menu > button"),
  ).toBeVisible();
  expect(await restarts(page)).toHaveLength(1);
  await page.evaluate(() =>
    window.dispatchEvent(new Event("ade-fixture-restart-reply")),
  );
  await expect(dialog).toBeHidden();
  await expect(
    page.getByRole("textbox", { name: "Terminal input", exact: true }),
  ).toBeFocused();
});

test(
  "the stopped tab and command palette ask again when its saved account reports a key",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await openMenu(page, { width: 1200, key: true, restart: true });
    await page.keyboard.press("Escape");
    const dialog = page.getByRole("dialog", { name: "Codex" });
    await page
      .locator(".terminal-standalone-menu")
      .getByRole("button", { name: "More actions", exact: true })
      .click();
    await page
      .getByRole("button", { name: "Start again", exact: true })
      .click();
    await expect(dialog.getByText(/work costs money/)).toBeVisible();
    expect(await restarts(page)).toEqual([]);
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();

    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("Start again");
    await palette
      .getByRole("option", { name: "Start again", exact: true })
      .click();
    await expect(dialog.getByText(/work costs money/)).toBeVisible();
    expect(await restarts(page)).toEqual([]);
    await expect(
      dialog.getByRole("button", { name: "Cancel", exact: true }),
    ).toBeFocused();
    await dialog
      .getByRole("button", { name: "Start again", exact: true })
      .click();
    await expect
      .poll(() => restarts(page))
      .toMatchObject([
        {
          args: {
            terminal_id: stoppedTab.id,
            expect_generation: 1,
            agent_terms: { payer: "key", overage: "none" },
          },
        },
      ]);
    await expect(dialog).toBeHidden();
  },
);
