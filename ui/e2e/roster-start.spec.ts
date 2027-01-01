import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type {
  Common_Account,
  Common_RoleRecovery,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ahead,
  ago,
  changeTeam,
  controlRequests,
  heldRelaunches,
  mainAccount,
  nightAccount,
  planQuestions,
  publishRole,
  publishTerminal,
  roles,
  singleProject,
  teamId,
  terminals,
  updateAccount,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  publishEvent,
  releaseAnswers,
} from "./support/late-answer";

const longName =
  "Разработчик платёжного шлюза и сопровождения международных переводов";
const accountName = accounts.find(
  (account) => account.id === mainAccount,
)!.label;
const startText = ru.team.roster.live;
const recoveryText = ru.control.recovery;
const id = (number: number) =>
  `01a254bc-f780-7887-8887-${String(number).padStart(12, "0")}`;

function anyAccountCharge(format: (account: string) => string): RegExp {
  const slot = "\uFFFC";
  const parts = format(slot)
    .split(slot)
    .map((part) => part.replace(/[.*+?^$(){}|[\]\\]/g, "\\$&"));
  return new RegExp("^" + parts.join(".+") + "$", "u");
}

function accountChargeLines(
  words: Pick<
    typeof en.core.launchAccount,
    "overagePossible" | "overageUnknown"
  >,
  account: string,
  warning?: string,
) {
  return [words.overagePossible, words.overageUnknown].map((format) => {
    const exact = format(account);
    return warning === exact
      ? ([exact, 1] as const)
      : ([anyAccountCharge(format), 0] as const);
  });
}

function stopped(position: number, title: string, resumable = false) {
  const source = terminals[0]!;
  return {
    ...source,
    id: id(position * 2),
    title,
    title_user: title,
    position,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 1 },
      reason: "exited",
      forced: false,
      at: ago(10),
    },
    agent: {
      ...source.agent!,
      role_id: id(position * 2 + 1),
      state: "ended",
      state_since: ago(10),
      session: {
        ...source.agent!.session,
        verification: resumable ? "verified" : "unverified",
        resumable,
      },
    },
  } satisfies Common_Terminal;
}

function recovery(waiting: string, next = ahead(90)): Common_RoleRecovery {
  return {
    on_reboot: true,
    on_reset: true,
    on_crash: true,
    pm_role_id: null,
    authority: "ade",
    revision: 1,
    duty_role_id: null,
    state: "waiting",
    cause: "reset",
    attempts: 1,
    waiting,
    next_check_at: next,
    deadline_at: ahead(120),
    last: null,
    ...(waiting === "sign_in" ? { waiting_account_id: mainAccount } : {}),
  };
}

const planned: Result<"account.plan.preview"> = {
  outcome: null,
  active: null,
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
};

const includedAccount = { ...accounts[0]!, overage: "none" as const };

function chosenPreview(
  account: Common_Account,
  plan = planned,
): Result<"account.plan.preview"> {
  return {
    ...plan,
    choice: {
      account_id: account.id,
      client: account.client,
      applies: true,
      reason: null,
      retry_at: null,
    },
  };
}

const pmTab = stopped(0, "ПМ");
const pm = {
  ...pmTab,
  state: "running",
  exit: null,
  agent: { ...pmTab.agent, state: "waiting_input" },
} satisfies Common_Terminal;

async function open(
  page: Page,
  agents: Common_Terminal[],
  setup: Pick<
    ControlSetup,
    | "accounts"
    | "launches"
    | "planPreviews"
    | "recovery"
    | "accountMove"
    | "handoverFiles"
    | "holdRelaunch"
    | "fullLimit"
  > & {
    localRole?: string;
    roleModels?: Record<string, string | null>;
    standalone?: Common_Terminal;
  } = {},
  tab = "agents",
  language: "ru" | "en" = "ru",
) {
  await page.addInitScript(
    (language) => localStorage.setItem("ade.ui.language.v1", language),
    language,
  );
  const { localRole, roleModels, standalone, ...coreSetup } = setup;
  const listed = [pm, ...agents].map((terminal) => {
    const agent = terminal.agent!;
    return {
      ...roles[1]!,
      id: agent.role_id,
      key: terminal === pm ? "pm" : `worker-${terminal.position}`,
      title: terminal.title,
      terminal_id: terminal.id,
      client: agent.client,
      state: agent.state,
      ...(roleModels && agent.role_id in roleModels
        ? { model: roleModels[agent.role_id] }
        : {}),
      ...(agent.role_id === localRole
        ? { local: { address: "http://localhost:11434/v1", model: "work" } }
        : {}),
      control: {
        ...roles[1]!.control!,
        set: terminal === pm ? ("pm" as const) : ("worker" as const),
        launch: null,
        started_by: { kind: "owner" as const },
      },
    };
  });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: listed,
    terminals: [pm, ...agents, ...(standalone ? [standalone] : [])],
    ...coreSetup,
  });
  await page.goto(
    tab === "common list"
      ? "/?section=agents"
      : `/?project=${teamId}&tab=${tab}`,
  );
}

const opener = (page: Page, tab: Common_Terminal) =>
  page.locator(`[data-opener="roster:${tab.id}"]`);
const row = (page: Page, tab: Common_Terminal) =>
  page.locator(".roster-item").filter({ has: opener(page, tab) });
const start = (page: Page, tab: Common_Terminal) =>
  row(page, tab).getByRole("button", { name: startText.start(tab.title) });
const state = (page: Page, tab: Common_Terminal) =>
  row(page, tab).locator(".agent-state");
const projectTab = (page: Page, name: string) =>
  page.locator(".project-tabs").getByRole("tab", { name, exact: true });
const starts = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "agent.relaunch")
    .map(({ args }) => args);

const signedOutAccounts = (id: string) =>
  accounts.map((account) =>
    account.id === id
      ? {
          ...account,
          sign_in: { ...account.sign_in, state: "signed_out" as const },
        }
      : account,
  );

test(
  "the running role tab shows why its API key was withheld",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const tab = {
      ...terminals[0]!,
      id: id(94),
      title: "Разработчик",
      title_user: "Разработчик",
      agent: { ...terminals[0]!.agent!, role_id: id(95) },
    } satisfies Common_Terminal;
    await open(page, [tab]);
    await opener(page, tab).click();
    const header = page.locator(".role-tab-header:visible");
    const line = header.locator("[data-key-route-refusal]");
    const waiting = header.locator(
      '.role-tab-state[data-state="waiting_key"]:visible',
    );
    await expect(line).toHaveCount(0);

    const path = "/home/user/.claude/settings.json";
    const refusal = { path, vendor: "Anthropic" } as const;
    await publishTerminal(page, {
      ...tab,
      key_route_refusal: { ...refusal, host: "gateway.example" },
    });
    await expect(line).toHaveText(
      `В ${path} указан другой адрес сервиса: gateway.example. Ключ не передан. Уберите этот адрес или выберите другой аккаунт.`,
    );
    await expect(line).toHaveAttribute("role", "status");
    await expect(waiting.first()).toHaveText("Ждёт");
    await shot(page, {
      path: info.outputPath("24-key-route-refusal.ru.390.png"),
    });

    await publishTerminal(page, { ...tab, key_route_refusal: refusal });
    await expect(line).toHaveText(
      `Из-за настроек в ${path} ключ может уйти не в Anthropic. Ключ не передан. Проверьте настройки или выберите другой аккаунт.`,
    );
    await publishTerminal(page, tab);
    await expect(line).toHaveCount(0);
    await expect(waiting).toHaveCount(0);

    await publishTerminal(page, {
      ...tab,
      key_route_refusal: refusal,
      state: "exited",
      process: null,
      exit: {
        status: { kind: "unix_code", code: 1 },
        reason: "exited",
        forced: false,
        at: ago(0),
      },
      agent: { ...tab.agent, state: "ended" },
    });
    await expect(waiting).toHaveCount(0);
    await expect(
      header.locator('.role-tab-state[data-state="ended"]:visible').first(),
    ).toHaveText("Остановлен");
    await expect(line).toBeVisible();
  },
);

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 1200]) {
    test(
      `a refused Claude API key gives the wait and its account link (${language}, ${width})`,
      { tag: "@nightly-webkit" },
      async ({ page }, info) => {
        const copy = {
          ru: {
            waiting: "Ждёт",
            stopped: "Остановлен",
            reason: "Claude Code не смог войти по ключу API.",
            repair: "Проверьте или замените ключ в настройках аккаунта.",
          },
          en: {
            waiting: "Waiting",
            stopped: "Stopped",
            reason: "Claude Code could not sign in with the API key.",
            repair: "Check or replace the key in the account settings.",
          },
        }[language];
        await page.setViewportSize({ width, height: 844 });
        const tab = {
          ...terminals[0]!,
          id: id(96),
          title: language === "ru" ? "Разработчик" : "Developer",
          agent: { ...terminals[0]!.agent!, role_id: id(97) },
        } satisfies Common_Terminal;
        const subscription = accounts.find(({ id }) => id === mainAccount)!;
        const linked: Common_Account = {
          ...subscription,
          kind: "api_key",
          key: {
            state: "stored",
            added_at: subscription.created_at,
            checked_at: subscription.created_at,
          },
        };
        await open(
          page,
          [tab],
          {
            accounts: accounts.map((account) =>
              account.id === mainAccount ? linked : account,
            ),
          },
          "agents",
          language,
        );
        await opener(page, tab).click();
        const header = page.locator(".role-tab-header:visible");
        const row = header.locator("[data-key-sign-in-refusal]");
        const badge = header.locator(".role-tab-state:visible").first();
        const refused = {
          ...tab,
          key_sign_in_refusal: { account_id: mainAccount },
        };
        await publishTerminal(page, refused);
        await expect(row.getByRole("status")).toHaveText(
          `${copy.reason} ${copy.repair}`,
        );
        await expect(badge).toHaveText(copy.waiting);
        await expect(badge).toHaveAttribute("data-state", "waiting_decision");
        const account = row.getByRole("link", {
          name: copy.repair,
          exact: true,
        });
        await expect(account).toHaveAttribute(
          "href",
          new RegExp(`[?&]settings=accounts.*#account-${mainAccount}$`),
        );
        await shot(page, {
          path: info.outputPath(`key-sign-in-wait.${language}.${width}.png`),
        });
        await updateAccount(page, subscription);
        await expect(row.getByRole("status")).toHaveText(copy.reason);
        await expect(badge).toHaveText(copy.waiting);
        await updateAccount(page, linked);

        await publishTerminal(page, tab);
        await expect(row).toHaveCount(0);
        await publishTerminal(page, {
          ...refused,
          state: "exited",
          process: null,
          exit: {
            status: { kind: "unix_code", code: 1 },
            reason: "exited",
            forced: false,
            at: ago(0),
          },
          agent: { ...tab.agent, state: "ended" },
        });
        await expect(row).toBeVisible();
        await expect(badge).toHaveText(copy.stopped);
        await account.click();
        await expect(page).toHaveURL(new RegExp(`#account-${mainAccount}$`));
      },
    );
  }
}

test("a lost tab keeps its lost label beside the linked-key refusal", async ({
  page,
}) => {
  const tab = {
    ...stopped(1, "Разработчик"),
    state: "lost",
    key_sign_in_refusal: { account_id: mainAccount },
  } satisfies Common_Terminal;
  await open(page, [tab]);
  await opener(page, tab).click();
  const header = page.locator(".role-tab-header:visible");
  await expect(header.locator("[data-key-sign-in-refusal]")).toBeVisible();
  await expect(header.locator(".role-tab-state:visible").first()).toHaveText(
    ru.terminal.role.lost,
  );
});

test(
  "a stopped agent starts from its roster row and the page stays on Agents",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    await open(page, [tab], {
      launches: ["started"],
      planPreviews: { [tab.agent.role_id]: planned },
    });
    await start(page, tab).click();
    await expect
      .poll(() => starts(page), { message: "the row sends the start request" })
      .toMatchObject([
        {
          role_id: tab.agent.role_id,
          expect_generation: tab.generation,
          session: "new",
          expect_account_id: mainAccount,
        },
      ]);
    await expect(opener(page, tab)).toHaveAttribute(
      "data-state",
      "waiting_input",
    );
    await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
  },
);

for (const language of ["ru", "en"] as const) {
  test(
    `ADE-1021 roster Start and Check have separate hit targets (${language})`,
    {
      annotation: [
        {
          type: "why-engines",
          description:
            "Start and Check both need pointer targets in Chromium and in the WebKit window.",
        },
        {
          type: "why-languages",
          description: "The two charge warnings wrap differently.",
        },
        {
          type: "why-widths",
          description:
            "The phone card, narrow desktop window and desktop roster place Start differently.",
        },
      ],
    },
    async ({ page }, info) => {
      const copy = language === "ru" ? ru : en;
      const tab = stopped(1, language === "ru" ? "Разработчик" : "Developer");
      const account: Common_Account = {
        ...includedAccount,
        overage: "unknown",
        label:
          language === "ru"
            ? "Claude, подписка команды международных переводов"
            : "Claude, subscription for the international payments team",
      };
      await page.setViewportSize({ width: 390, height: 844 });
      await open(
        page,
        [tab],
        {
          accounts: [account, ...accounts.slice(1)],
          planPreviews: { [tab.agent.role_id]: chosenPreview(account) },
        },
        "agents",
        language,
      );
      const item = row(page, tab);
      const launch = item.getByRole("button", {
        name: copy.team.roster.live.start(tab.title),
        exact: true,
      });
      const check = item.getByRole("button", {
        name: copy.accounts.extraCharges.check,
        exact: true,
      });
      const warning = item.getByText(
        copy.core.launchAccount.overageUnknown(account.label),
        { exact: true },
      );
      await expect(launch).toBeEnabled();
      await expect(check).toBeEnabled();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));

      for (const [width, height] of [
        [390, 844],
        [800, 600],
        [1200, 900],
      ] as const) {
        await page.setViewportSize({ width, height });
        await launch.scrollIntoViewIfNeeded();
        await check.scrollIntoViewIfNeeded();
        const buttons = [];
        for (const button of [launch, check]) {
          buttons.push(
            await button.evaluate((element) => {
              const { left, top, bottom, width, height } =
                element.getBoundingClientRect();
              const hit = document.elementFromPoint(
                left + width / 2,
                top + height / 2,
              );
              return {
                box: { left, top, bottom, width, height },
                hit: element.contains(hit),
                target: hit?.closest("button")?.textContent?.trim(),
              };
            }),
          );
        }
        await expect(warning).toBeVisible();
        const warningBox = await warning.evaluate((element) => {
          const { left, top, bottom, width, height } =
            element.getBoundingClientRect();
          return { left, top, bottom, width, height };
        });
        await info.attach(`roster-boxes-${language}-${width}.json`, {
          body: JSON.stringify({
            start: buttons[0],
            check: buttons[1],
            warningBox,
          }),
          contentType: "application/json",
        });
        expect(
          buttons.map(({ hit }) => hit),
          `both button centres are clickable at ${width}px`,
        ).toEqual([true, true]);
        expect(
          warningBox.top,
          `the warning is below Start at ${width}px`,
        ).toBeGreaterThanOrEqual(buttons[0]!.box.bottom);
        expect(
          buttons[1]!.box.top,
          `Check has its own row at ${width}px`,
        ).toBeGreaterThanOrEqual(warningBox.bottom);
        await expectWholeRowWords(warning);

        if (width === 390 && language === "ru") {
          await shot(page, {
            path: info.outputPath("ade-1021-roster-ru-390-start-check.png"),
            animations: "disabled",
          });
        }
      }
    },
  );
}

for (const language of ["en", "ru"] as const) {
  test(
    `Start describes the cost of the preview account in the row and tab (${language})`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "ADE-906 calls for the warning in both shipped languages",
      },
    },
    async ({ page }) => {
      const copy = language === "en" ? en : ru;
      const paid = copy.core.launchAccount.paidStart;
      const maybe = copy.core.launchAccount.maybePaidStart;
      const charge = copy.core.launchAccount;
      const cases = [
        { kind: "api_key", overage: "none", warning: paid },
        { kind: "prepaid", overage: "none", warning: paid },
        {
          kind: "subscription",
          overage: "possible",
          warning: charge.overagePossible,
        },
        {
          kind: "subscription",
          overage: "unknown",
          warning: charge.overageUnknown,
        },
        { kind: "subscription", overage: "none", warning: undefined },
        {
          kind: "subscription",
          overage: "none",
          warning: paid,
          method: "api_key_helper",
        },
        {
          kind: "subscription",
          overage: "none",
          warning: undefined,
          method: "oauth_token",
        },
        {
          kind: "subscription",
          overage: "possible",
          warning: charge.overagePossible,
          method: "oauth_token",
        },
        {
          kind: "subscription",
          overage: "unknown",
          warning: maybe,
          method: null,
          state: "unknown",
        },
      ] as const;
      const targets = cases.map((each, index) => ({
        tab: stopped(
          index + 1,
          language === "en" ? `Agent ${index + 1}` : `Агент ${index + 1}`,
        ),
        account: {
          ...includedAccount,
          id: id(100 + index),
          label:
            language === "en" ? `Account ${index + 1}` : `Аккаунт ${index + 1}`,
          kind: each.kind,
          overage: each.overage,
          sign_in: {
            ...includedAccount.sign_in,
            method: "method" in each ? each.method : "claude.ai",
            ...("state" in each ? { state: each.state } : {}),
          },
        },
        warning: each.warning,
      }));
      await addLateAnswers(page);
      await open(
        page,
        targets.map(({ tab }) => tab),
        {
          accounts: [
            includedAccount,
            ...accounts.slice(1),
            ...targets.map(({ account }) => account),
          ],
          launches: ["started", "started"],
          planPreviews: Object.fromEntries(
            targets.map(({ tab, account }) => [
              tab.agent.role_id,
              chosenPreview(account),
            ]),
          ),
        },
        "agents",
        language,
      );
      const heading = page.locator(".role-view-terminal .stopped-role");
      const rosterTab = projectTab(page, copy.team.roster.title);
      const startOnTab = page.locator(".stopped-role").getByRole("button", {
        name: copy.terminal.role.start,
        exact: true,
      });
      const startInRow = (tab: Common_Terminal) =>
        row(page, tab).getByRole("button", {
          name: copy.team.roster.live.start(tab.title),
        });
      for (const { tab, account, warning: expected } of targets) {
        const warning =
          typeof expected === "function" ? expected(account.label) : expected;
        const lines = [
          [paid, warning === paid ? 1 : 0] as const,
          [maybe, warning === maybe ? 1 : 0] as const,
          ...accountChargeLines(charge, account.label, warning),
        ];
        await expect(startInRow(tab)).toHaveAccessibleDescription(
          new RegExp(account.label),
        );
        if (warning)
          await expect(startInRow(tab)).toHaveAccessibleDescription(
            new RegExp(warning),
          );
        for (const [words, count] of lines)
          await expect(
            row(page, tab).getByText(words, { exact: true }),
            `${account.sign_in.method}, ${account.kind}, overage ${account.overage}: the row names the chosen account's cost`,
          ).toHaveCount(count);
        await opener(page, tab).click();
        await expect(heading.locator("[data-launch-account]")).toContainText(
          account.label,
        );
        for (const [words, count] of lines) {
          await expect(
            heading.getByText(words, { exact: true }),
            "the tab gives the same cost hint",
          ).toHaveCount(count);
          if (!count)
            await expect(
              page
                .locator(".role-tab-header")
                .getByText(words, { exact: true }),
            ).toHaveCount(0);
        }
        if (warning)
          await expect(startOnTab).toHaveAccessibleDescription(
            new RegExp(warning),
          );
        await rosterTab.click();
      }

      await startInRow(targets[0]!.tab).click();
      await opener(page, targets[1]!.tab).click();
      await startOnTab.click();
      await expect
        .poll(() => starts(page))
        .toMatchObject(
          targets.slice(0, 2).map(({ tab, account }) => ({
            role_id: tab.agent.role_id,
            expect_generation: tab.generation,
            expect_account_id: account.id,
            session: "new",
          })),
        );
      await rosterTab.click();
      const { tab: updated, account: updatedAccount } = targets[4]!;
      await publishEvent(page, "account.updated", 80, {
        account: { ...updatedAccount, overage: "possible" },
      });
      await expect(
        row(page, updated).getByText(
          charge.overagePossible(updatedAccount.label),
          { exact: true },
        ),
      ).toBeVisible();
      await answerWith(
        page,
        "account.plan.preview",
        chosenPreview(targets[1]!.account),
      );
      await publishEvent(page, "account.project.updated", 81, {
        settings: { project_id: teamId, auto_move: false, allowed: [] },
      });
      await expect(
        row(page, updated).getByText(paid, { exact: true }),
      ).toBeVisible();
      for (const [words, count] of accountChargeLines(
        charge,
        updatedAccount.label,
      )) {
        await expect(
          row(page, updated).getByText(words, { exact: true }),
        ).toHaveCount(count);
      }
    },
  );
}

test(
  "the OpenCode cost hint uses the model for the next launch on the row and tab",
  { tag: "@chromium" },
  async ({ page }) => {
    const client = "open_code2" as const;
    const local = "ade-local/team-model";
    const hosted = "provider/hosted-model";
    const words = ru.core.launchAccount;
    const key = {
      ...accounts[0]!,
      id: id(100),
      client,
      label: "OpenCode по ключу",
      kind: "api_key" as const,
    };
    const byPlan = {
      ...includedAccount,
      id: id(102),
      client,
      label: "OpenCode в плане проекта",
    };
    const subscription = {
      ...accounts[0]!,
      id: id(101),
      client,
      label: "OpenCode по подписке",
    };
    const subscriptionWarning = words.overageUnknown(subscription.label);
    const setups = [
      {
        title: "Подписка по плану без доплаты",
        account: byPlan,
        previewModel: local,
        roleModel: hosted,
        chosen: false,
        warning: undefined,
      },
      {
        title: "Свой сервер в роли",
        account: subscription,
        previewModel: hosted,
        roleModel: local,
        chosen: true,
        warning: undefined,
      },
      {
        title: "Внешняя модель на платном аккаунте",
        account: key,
        previewModel: local,
        roleModel: hosted,
        chosen: true,
        warning: words.paidStart,
      },
      {
        title: "Внешняя модель в роли",
        account: subscription,
        previewModel: local,
        roleModel: hosted,
        chosen: true,
        warning: subscriptionWarning,
      },
      {
        title: "Модель не указана",
        account: subscription,
        previewModel: local,
        roleModel: null,
        chosen: true,
        warning: subscriptionWarning,
      },
    ];
    const targets = setups.map((setup, index) => {
      const tab = stopped(index + 1, setup.title);
      return {
        ...setup,
        tab: {
          ...tab,
          agent: {
            ...tab.agent,
            client,
            model: setup.roleModel === local ? hosted : local,
            session: { ...tab.agent.session, client },
          },
        } satisfies Common_Terminal,
      };
    });
    await open(
      page,
      targets.map(({ tab }) => tab),
      {
        accounts: [...accounts, byPlan, key, subscription],
        roleModels: Object.fromEntries(
          targets.map(({ tab, roleModel }) => [tab.agent.role_id, roleModel]),
        ),
        planPreviews: Object.fromEntries(
          targets.map(({ tab, account, chosen, previewModel }) => {
            const plan = {
              ...planned,
              next: {
                ...planned.next!,
                account_id: byPlan.id,
                client,
                model: previewModel,
              },
            };
            return [
              tab.agent.role_id,
              chosen ? chosenPreview(account, plan) : plan,
            ];
          }),
        ),
      },
    );
    const header = page.locator(".role-view-terminal .stopped-role");
    for (const { tab, account, warning } of targets) {
      await expect(start(page, tab)).toHaveAccessibleDescription(
        new RegExp(account.label),
      );
      const lines = [
        [words.paidStart, warning === words.paidStart ? 1 : 0] as const,
        ...accountChargeLines(words, account.label, warning),
      ];
      if (warning === subscriptionWarning) {
        await expect(start(page, tab)).toHaveAccessibleDescription(
          new RegExp(subscriptionWarning),
        );
      }
      for (const [line, count] of lines) {
        // Both starts can refer to the one visible warning for their shared subscription.
        const scope =
          line === subscriptionWarning
            ? page.locator(".roster-start")
            : row(page, tab);
        await expect(
          scope.getByText(line, { exact: true }),
          `${tab.title}: the row uses the model for the next launch`,
        ).toHaveCount(count);
      }
      await opener(page, tab).click();
      await expect(header.locator("[data-launch-account]")).toContainText(
        account.label,
      );
      for (const [line, count] of lines) {
        await expect(
          header.getByText(line, { exact: true }),
          `${tab.title}: the tab uses the model for the next launch`,
        ).toHaveCount(count);
        if (!count)
          await expect(
            page.locator(".role-tab-header").getByText(line, { exact: true }),
          ).toHaveCount(0);
      }
      await projectTab(page, ru.team.roster.title).click();
    }
  },
);

const paidAccount = {
  ...includedAccount,
  id: id(102),
  kind: "prepaid" as const,
  label: "Claude, оплаченный аккаунт команды международных переводов",
};

test(
  "ADE-1092 390 roster opening leaves room for the four-row payer without another scroll",
  {
    annotation: {
      type: "why-engines",
      description:
        "The 390px opening and final payer wrapping are checked in both engines.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addLateAnswers(page);
    const tab = stopped(1, longName);
    const op = "account.plan.preview";
    await open(page, [tab], {
      accounts: [includedAccount, ...accounts.slice(1), paidAccount],
      planPreviews: { [tab.agent.role_id]: chosenPreview(paidAccount) },
    });
    await expect(
      row(page, tab).getByText(ru.core.launchAccount.paidStart, {
        exact: true,
      }),
    ).toBeVisible();
    await holdAnswers(page, op);
    await opener(page, tab).click();
    await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    await answerIsLate(page);

    const card = page.locator(".role-view-terminal .stopped-role");
    const startButton = card.getByRole("button", {
      name: ru.terminal.role.start,
      exact: true,
    });
    const output = card.getByRole("button", {
      name: ru.terminal.transcript.show,
      exact: true,
    });
    const payer = card.locator("[data-launch-account]");
    const cost = card.locator(".role-launch-cost");
    await expect(payer).toHaveText(ru.accounts.plan.checking);
    await expect(cost).toHaveCount(0);
    await page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      );
    });
    const geometry = async () => ({
      start: await startButton.boundingBox(),
      output: await output.boundingBox(),
      scroll: await page.evaluate(() => {
        const body = document.querySelector(".pane .project-body");
        const pane = body?.closest(".pane");
        const scroller =
          [body, pane].find(
            (element) =>
              element && getComputedStyle(element).overflowY === "auto",
          ) ?? document.scrollingElement;
        return scroller?.scrollTop;
      }),
    });
    const payerRows = () =>
      payer.evaluate((line) => {
        const range = new Range();
        range.selectNodeContents(line);
        return [
          ...new Set(Array.from(range.getClientRects(), (rect) => rect.y)),
        ];
      });
    expect(
      await payerRows(),
      "The provisional account occupies one row",
    ).toHaveLength(1);
    const before = await geometry();
    expect(before.start).not.toBeNull();
    expect(before.output).not.toBeNull();

    await releaseAnswers(page);
    await expect(payer).toContainText(paidAccount.label);
    await expect(payer).toContainText("Программа и модель:");
    await expect(cost).toHaveText(ru.core.launchAccount.paidStart);
    await expect(
      page.locator(".project-terminals").getByText(ru.accounts.plan.checking, {
        exact: true,
      }),
    ).toHaveCount(0);
    expect(
      await payerRows(),
      "The final account sentence occupies four rows",
    ).toHaveLength(4);
    const after = await geometry();
    expect
      .soft(after, "Late answers keep the roster opening's scroll and actions")
      .toEqual(before);
    for (const control of [startButton, payer, cost]) {
      await expect.soft(control).toBeInViewport({ ratio: 1 });
      const visible = await control.evaluate((element) => {
        const range = new Range();
        range.selectNodeContents(element);
        const fragments = Array.from(range.getClientRects()).filter(
          ({ width, height }) => width > 0 && height > 0,
        );
        return (
          fragments.length > 0 &&
          fragments.every(({ left, top, width, height }) =>
            element.contains(
              document.elementFromPoint(left + width / 2, top + height / 2),
            ),
          )
        );
      });
      expect
        .soft(visible, "Every visible fragment belongs to the intended row")
        .toBe(true);
    }
    expect(
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch"),
    ).toEqual([]);
  },
);

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const) {
  test(
    `the paid Start hint fits a long account name at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the mobile card, minimum desktop window and wide table place the Start hint differently",
      },
    },
    async ({ context, page }, info) => {
      await page.setViewportSize({ width, height });
      const tab = stopped(1, longName);
      await open(page, [tab], {
        accounts: [includedAccount, ...accounts.slice(1), paidAccount],
        planPreviews: { [tab.agent.role_id]: chosenPreview(paidAccount) },
      });
      const paid = ru.core.launchAccount.paidStart;
      const item = row(page, tab);
      await expect(item.getByText(paid, { exact: true })).toBeVisible();
      await expect(start(page, tab)).toBeEnabled();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expectWholeRowWords(
        item
          .locator(".roster-start")
          .getByText(ru.core.launchAccount.newChosen(paidAccount.label)),
      );
      await expectWholeRowWords(item.getByText(paid, { exact: true }));
      const gap = await item
        .locator(".roster-start .role-action-reason")
        .first()
        .evaluate((accountLine) => {
          const cost = accountLine.nextElementSibling!;
          const afterAccount = Number.parseFloat(
            getComputedStyle(accountLine).paddingBlockEnd,
          );
          const beforeCost = Number.parseFloat(
            getComputedStyle(cost).paddingBlockStart,
          );
          return (
            cost.getBoundingClientRect().top +
            beforeCost -
            (accountLine.getBoundingClientRect().bottom - afterAccount)
          );
        });
      expect(gap, "the cost is one spacing step below the account").toBeCloseTo(
        4,
      );
      await item.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-906-ru-${width}-paid-start.png`),
        animations: "disabled",
      });
      if (width === 390 || width === 800) {
        await opener(page, tab).click();
        const heading = page.locator(".role-view-terminal .stopped-role");
        const cost = heading.getByText(paid, { exact: true });
        await expect(cost).toBeVisible();
        await expectWholeRowWords(
          heading.locator("[data-launch-account]"),
          ".role-view-terminal .stopped-role",
        );
        await expectWholeRowWords(cost, ".role-view-terminal .stopped-role");
        const tabStart = page.locator(".stopped-role").getByRole("button", {
          name: ru.terminal.role.start,
          exact: true,
        });
        await tabStart.scrollIntoViewIfNeeded();
        await expect(tabStart).toBeInViewport({ ratio: 1 });
        await expect(cost).toBeInViewport({ ratio: 1 });
        await shot(page, {
          path: info.outputPath(`ade-906-ru-${width}-paid-start-tab.png`),
          animations: "disabled",
        });

        if (width === 800) return;
        const extraPage = await context.newPage();
        try {
          await extraPage.setViewportSize({ width, height });
          const overage = {
            ...paidAccount,
            kind: "subscription" as const,
            overage: "possible" as const,
            label: "Claude, подписка команды международных переводов",
          };
          await open(extraPage, [tab], {
            accounts: [includedAccount, ...accounts.slice(1), overage],
            planPreviews: { [tab.agent.role_id]: chosenPreview(overage) },
          });
          const extraItem = row(extraPage, tab);
          const extraCost = extraItem.getByText(
            ru.core.launchAccount.overagePossible(overage.label),
            { exact: true },
          );
          await expect(extraCost).toBeVisible();
          await extraPage.evaluate(() =>
            document.fonts.ready.then(() => undefined),
          );
          await expectWholeRowWords(
            extraItem.getByText(ru.core.launchAccount.newChosen(overage.label)),
          );
          await expectWholeRowWords(extraCost);
          await extraItem.scrollIntoViewIfNeeded();
          await shot(extraPage, {
            path: info.outputPath("ade-906-ru-390-overage-start.png"),
            animations: "disabled",
          });
        } finally {
          await extraPage.close();
        }
      }
    },
  );
}

test("ADE-1145 the roster names the account the guarded Start selects", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const selected = { ...includedAccount, id: id(11451), label: "Выбранный" };
  const plannedAccount = {
    ...includedAccount,
    id: id(11452),
    label: "По плану",
  };
  const previous = {
    client: includedAccount.client,
    account_id: includedAccount.id,
    resolved_by: "role",
  } as const;
  const changed = {
    ...stopped(1, "Сменит аккаунт"),
    accounts: [previous],
  };
  const same = {
    ...stopped(2, "Сохранит аккаунт"),
    accounts: [previous],
  };
  const plan = {
    ...planned,
    next: { ...planned.next!, account_id: plannedAccount.id },
  };
  await open(
    page,
    [changed, same],
    {
      accounts: [
        includedAccount,
        selected,
        plannedAccount,
        ...accounts.slice(1),
      ],
      planPreviews: {
        [changed.agent.role_id]: chosenPreview(selected, plan),
        [same.agent.role_id]: chosenPreview(includedAccount, plan),
      },
      launches: ["started"],
    },
    "common list",
  );
  const item = (title: string) =>
    page.locator(".global-roster .roster-item").filter({
      has: page.getByText(title, { exact: true }),
    });
  const start = (title: string) =>
    item(title).getByRole("button", {
      name: ru.terminal.role.start,
      exact: true,
    });
  const next = (title: string) =>
    item(title).locator(".agent-row-account .global-roster-next-account");
  await expect(start(changed.title)).toBeEnabled();
  await expect(start(same.title)).toBeEnabled();
  await expect(next(changed.title)).toBeVisible();
  await expect(next(changed.title)).toHaveText("Дальше: " + selected.label);
  expect(await next(changed.title).getAttribute("title")).toContain(
    ru.core.launchAccount.newChosen(selected.label),
  );
  await expect(next(changed.title)).not.toContainText(plannedAccount.label);
  await expect(next(same.title)).toHaveCount(0);
  expect(await starts(page)).toEqual([]);
  await start(changed.title).click();
  await expect
    .poll(() => starts(page))
    .toMatchObject([
      {
        role_id: changed.agent.role_id,
        expect_generation: changed.generation,
        session: "new",
        expect_account_id: selected.id,
      },
    ]);
});

test("ADE-1145 a lasting Start refusal stays visible beside its button", async ({
  page,
}, info) => {
  const stoppedRole = stopped(1, "Разработчик", true);
  const tab = {
    ...stoppedRole,
    restore_limit: { resets_at: null },
    agent: { ...stoppedRole.agent, notes: ["lease_held"] },
  } satisfies Common_Terminal;
  await open(
    page,
    [tab],
    {
      accounts: [includedAccount, ...accounts.slice(1)],
      planPreviews: { [tab.agent.role_id]: planned },
    },
    "common list",
  );
  const action = page.locator(".global-roster .global-roster-relaunch");
  const button = action.getByRole("button");
  const reason = action
    .locator(".role-action-reason")
    .getByText(ru.terminal.role.leaseHeld, { exact: true });
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(button).toBeDisabled();
    await expect(button).toHaveAccessibleDescription(
      ru.terminal.role.leaseHeld,
    );
    await expectWholeRowWords(reason);
    await shot(page, {
      path: info.outputPath(
        `ade-1145-${info.project.name}-ru-${width}-lasting.png`,
      ),
      animations: "disabled",
    });
  }
});

test("ADE-1145 a disabled sibling keeps its reason and height during Start", async ({
  page,
}) => {
  const ready = stopped(1, "Исполнитель");
  const blocked = stopped(2, "Ревьюер", true);
  const held = {
    ...blocked,
    restore_limit: { resets_at: null },
    agent: { ...blocked.agent, notes: ["lease_held"] },
  } satisfies Common_Terminal;
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(
    page,
    [ready, held],
    {
      accounts: [includedAccount, ...accounts.slice(1)],
      planPreviews: {
        [ready.agent.role_id]: planned,
        [held.agent.role_id]: planned,
      },
      launches: ["started"],
      holdRelaunch: true,
    },
    "common list",
  );
  const rows = page.locator(".global-roster .roster-item");
  const item = rows.filter({
    has: page.getByText(held.title, { exact: true }),
  });
  const reason = item
    .locator(".role-action-reason")
    .getByText(ru.terminal.role.leaseHeld, { exact: true });
  const start = rows
    .filter({ has: page.getByText(ready.title, { exact: true }) })
    .locator(".global-roster-relaunch button");
  await expect(start).toBeEnabled();
  await expect(item.locator(".global-roster-relaunch button")).toBeDisabled();
  await expectWholeRowWords(reason);
  await page.evaluate(() => document.fonts.ready);
  const height = () =>
    item.evaluate((row) => row.getBoundingClientRect().height);
  const before = await height();
  await start.click();
  await expect.poll(() => heldRelaunches(page)).toBe(1);
  await expect(
    item.locator(".global-roster-relaunch button"),
  ).toHaveAccessibleDescription(ru.terminal.role.busy);
  await expectWholeRowWords(reason);
  expect(await height()).toBe(before);
  expect(await heldRelaunches(page, true)).toBe(1);
});

test("ADE-1145 a shared charge notice leaves the next account visible on the other row", async ({
  page,
}) => {
  const shared = {
    ...paidAccount,
    kind: "subscription" as const,
    overage: "possible" as const,
    label: "Claude, подписка",
  };
  const previous = {
    client: includedAccount.client,
    account_id: includedAccount.id,
    resolved_by: "role",
  } as const;
  const first = { ...stopped(1, "Исполнитель"), accounts: [previous] };
  const second = { ...stopped(2, "Ревьюер"), accounts: [previous] };
  await open(
    page,
    [first, second],
    {
      accounts: [includedAccount, shared],
      planPreviews: {
        [first.agent.role_id]: chosenPreview(shared),
        [second.agent.role_id]: chosenPreview(shared),
      },
    },
    "common list",
  );
  const rows = page
    .locator(".global-roster .roster-item")
    .filter({ has: page.locator(".global-roster-relaunch") });
  const warning = rows.locator(".role-launch-cost");
  await expect(warning).toHaveCount(1);
  await expect(warning).toHaveText(
    ru.core.launchAccount.overagePossible(shared.label),
  );
  const other = rows.filter({ hasNot: page.locator(".role-launch-cost") });
  const next = other.locator(".global-roster-next-account");
  await expect(next).toHaveText("Дальше: " + shared.label);
  await expectWholeRowWords(next);
  const button = other.locator(".global-roster-relaunch button");
  await expect(button).toBeEnabled();
  const id = await warning.getAttribute("id");
  expect(id).toBeTruthy();
  expect(
    (await button.getAttribute("aria-describedby"))?.split(/\s+/),
  ).toContain(id);
  expect(await starts(page)).toEqual([]);
});

test("ADE-1145 Start keeps the other rows and actions in place", async ({
  context,
}, info) => {
  test.setTimeout(90_000);
  const viewports = [
    { width: 390, height: 960 },
    { width: 800, height: 900 },
    { width: 1024, height: 900 },
    { width: 1200, height: 900 },
    { width: 1440, height: 900 },
    { width: 2560, height: 1080 },
  ];
  const phone = viewports[0]!;
  for (const language of ["ru", "en"] as const) {
    const copy = language === "ru" ? ru : en;
    const page = await context.newPage();
    try {
      const selected = {
        ...includedAccount,
        id: id(11453),
        label: language === "ru" ? "Claude, резервный" : "Claude, backup",
      };
      const overage = {
        ...paidAccount,
        kind: "subscription" as const,
        overage: "possible" as const,
        label: language === "ru" ? "Claude, подписка" : "Claude, subscription",
      };
      const previous = {
        client: includedAccount.client,
        account_id: includedAccount.id,
        resolved_by: "role",
      } as const;
      const changed = {
        ...stopped(
          1,
          language === "ru" ? longName : "International payments developer",
        ),
        accounts: [previous],
      };
      const same = {
        ...stopped(2, language === "ru" ? "Ревьюер" : "Reviewer"),
        accounts: [previous],
      };
      const paid = stopped(3, language === "ru" ? "Проверяющий" : "Verifier");
      await page.setViewportSize(phone);
      await open(
        page,
        [changed, same, paid],
        {
          accounts: [includedAccount, selected, overage],
          planPreviews: {
            [changed.agent.role_id]: chosenPreview(selected),
            [same.agent.role_id]: chosenPreview(includedAccount),
            [paid.agent.role_id]: chosenPreview(overage),
          },
          launches: ["started", "no_account"],
          holdRelaunch: true,
        },
        "common list",
        language,
      );
      const item = (tab: Common_Terminal) =>
        page.locator(".global-roster .roster-item").filter({
          has: page.getByText(tab.title, { exact: true }),
        });
      const button = (tab: Common_Terminal) =>
        item(tab).locator(".global-roster-relaunch").getByRole("button", {
          name: copy.terminal.role.start,
          exact: true,
        });
      const next = (tab: Common_Terminal) =>
        item(tab).locator(".global-roster-next-account");
      const positions = () =>
        page.locator(".global-roster .roster-item").evaluateAll((rows) =>
          rows.map((row) => {
            const button = row
              .querySelector(".global-roster-relaunch button")
              ?.getBoundingClientRect();
            return {
              height: row.getBoundingClientRect().height,
              x: button?.x,
              y: button && button.y + window.scrollY,
            };
          }),
        );
      const before = new Map<number, Awaited<ReturnType<typeof positions>>>();
      const capture = async (
        phase: "ready" | "starting" | "started" | "refused",
      ) => {
        for (const viewport of viewports) {
          await page.setViewportSize(viewport);
          if (phase === "ready") await expectWholeRowWords(next(changed));
          if (phase === "refused")
            await expectWholeRowWords(item(same).locator(".agent-row-state"));
          if (phase === "ready" && viewport.width === 1200) {
            for (const tab of [changed, same, paid]) {
              const model = item(tab).locator(".agent-row-model");
              await expect(model).toContainText("Claude Opus 5.5");
              for (const cell of [
                model,
                item(tab).locator(".agent-row-task"),
              ]) {
                await expectWholeRowWords(cell);
                expect(
                  await cell.evaluate((el) => el.scrollWidth <= el.clientWidth),
                ).toBe(true);
              }
            }
          }
          if (phase === "ready" && viewport.width === 800) {
            for (const tab of [changed, same, paid]) {
              const link = item(tab).locator(".agent-row");
              const card = await link.boundingBox();
              const arrow = await link.locator(".agent-row-open").boundingBox();
              const start = await button(tab).boundingBox();
              expect(card).not.toBeNull();
              expect(arrow).not.toBeNull();
              expect(start).not.toBeNull();
              expect(start!.x).toBeGreaterThanOrEqual(card!.x);
              expect(start!.x + start!.width).toBeLessThanOrEqual(arrow!.x);
              expect(start!.y).toBeGreaterThanOrEqual(card!.y);
              expect(start!.y + start!.height).toBeLessThanOrEqual(
                card!.y + card!.height,
              );
            }
          }
          if (phase === "ready") before.set(viewport.width, await positions());
          if (phase === "starting") {
            await expect(next(changed)).toContainText(selected.label);
            await expect(
              item(paid).getByText(
                copy.core.launchAccount.overagePossible(overage.label),
                { exact: true },
              ),
            ).toBeVisible();
            await expect
              .poll(positions, {
                message: `row height and button position at ${viewport.width}px`,
              })
              .toEqual(before.get(viewport.width));
          }
          await shot(page, {
            path: info.outputPath(
              `ade-1145-${info.project.name}-${language}-${viewport.width}-${phase}.png`,
            ),
            animations: "disabled",
          });
        }
      };
      await expect(button(changed)).toBeEnabled();
      await expect(button(same)).toBeEnabled();
      await expect(next(changed)).toContainText(selected.label);
      await expect(button(paid)).toBeEnabled();
      await expect(next(same)).toHaveCount(0);
      await expect(
        item(paid).getByText(
          copy.core.launchAccount.overagePossible(overage.label),
          { exact: true },
        ),
      ).toBeVisible();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await capture("ready");

      await page.setViewportSize(phone);
      await button(changed).click();
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      await page.mouse.move(0, 0);
      await expect(button(same)).toBeDisabled();
      for (const tab of [changed, same, paid]) {
        await expect(button(tab)).toBeDisabled();
        await expect(button(tab)).toHaveAttribute(
          "title",
          copy.terminal.role.busy,
        );
        await expect(button(tab)).toHaveAccessibleDescription(
          copy.terminal.role.busy,
        );
        await expect(
          item(tab)
            .locator(".role-action-reason")
            .getByText(copy.terminal.role.busy, { exact: true }),
        ).toHaveCount(0);
      }
      await expect(button(same)).toHaveAccessibleDescription(
        copy.terminal.role.busy,
      );
      await expect(
        item(changed).locator(".agent-row-state .core-progress"),
      ).toContainText(copy.terminal.startingRole.replace(/…$/, ""));
      await capture("starting");
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(item(changed)).toBeVisible();
      await expect(button(changed)).toHaveCount(0);
      await expect(button(same)).toBeEnabled();
      await capture("started");

      await page.setViewportSize(phone);
      await button(same).click();
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(
        item(same)
          .locator(":scope > .global-roster-refusal")
          .getByRole("alert"),
      ).toBeVisible();
      await capture("refused");
    } finally {
      await page.close();
    }
  }
});

test(
  "the all-agents list names the cost of starting the lost agent",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const tab = {
      ...stopped(1, "Разработчик интеграций"),
      state: "lost" as const,
    };
    await open(
      page,
      [tab],
      {
        accounts: [includedAccount, ...accounts.slice(1), paidAccount],
        planPreviews: { [tab.agent.role_id]: chosenPreview(paidAccount) },
        launches: ["no_account"],
      },
      "common list",
    );
    const item = page.locator(".global-roster .roster-item").filter({
      has: page.getByText(tab.title, { exact: true }),
    });
    const action = item.locator(".global-roster-relaunch");
    const button = action.getByRole("button", {
      name: ru.terminal.role.newSession,
      exact: true,
    });
    const paid = ru.core.launchAccount.paidStart;
    const cost = action.getByText(paid, { exact: true });
    await expect(button).toBeEnabled();
    await expect(cost, "the all-agents Start shows the cost").toBeVisible();
    await expect(button).toHaveAccessibleDescription(new RegExp(paid));
    await expect(action.locator(".role-tab-action")).toHaveCSS(
      "row-gap",
      "4px",
    );
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await expectWholeRowWords(
      action.getByText(ru.core.launchAccount.newChosen(paidAccount.label)),
    );
    await expectWholeRowWords(cost);
    await item.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath("ade-906-ru-390-paid-start-global.png"),
      animations: "disabled",
    });
    await button.click();
    await expect(item.getByRole("alert")).toBeVisible();
    await expect(cost).toHaveCount(0);
  },
);

test(
  "a refused start stays under its own row when another agent's row changes",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const other = stopped(2, "Проверяющий");
    await open(page, [tab, other], { launches: ["no_account"] });
    await start(page, tab).click();
    const refusal = row(page, tab).getByRole("alert");
    await expect(
      refusal,
      "the refused start is answered in its row",
    ).toContainText("нет зарегистрированного аккаунта");
    await publishTerminal(page, {
      ...other,
      state: "running",
      agent: { ...other.agent, state: "waiting_input" },
    });
    await expect(opener(page, other)).toHaveAttribute(
      "data-state",
      "waiting_input",
    );
    await expect(refusal).toBeVisible();
    await expect(refusal).toContainText("нет зарегистрированного аккаунта");
    await expect(row(page, other).getByRole("alert")).toHaveCount(0);
  },
);

test(
  "a refusal appears in the roster only after a press in that row",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const refusal = "нет зарегистрированного аккаунта";
    await open(page, [tab], {
      launches: ["no_account", "no_account", "no_account"],
    });
    const tabStart = page.locator(".stopped-role").getByRole("button", {
      name: "Запустить",
      exact: true,
    });
    const tabRefusal = () =>
      page.getByRole("alert").filter({ hasText: refusal });
    await opener(page, tab).click();
    await tabStart.click();
    await expect(tabRefusal()).toHaveCount(1);
    await projectTab(page, "Агенты").click();
    await expect(
      row(page, tab).getByRole("alert"),
      "a tab refusal is never repeated under the row",
    ).toHaveCount(0);

    await page
      .getByRole("button", { name: "Добавить роль", exact: true })
      .click();
    await start(page, tab).click();
    await expect(row(page, tab).getByRole("alert")).toContainText(refusal);
    await expect(tabRefusal()).toHaveCount(1);

    await opener(page, tab).click();
    await tabStart.click();
    await expect.poll(() => starts(page)).toHaveLength(3);
    await expect(tabRefusal()).toHaveCount(1);
    await projectTab(page, "Агенты").click();
    await expect(row(page, tab).getByRole("alert")).toHaveCount(0);
  },
);

test(
  "using the roster leaves a typed replacement draft on its tab",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик", true);
    await open(page, [tab], { handoverFiles: [] });
    await opener(page, tab).click();
    const header = page.locator(".role-tab-header");
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await header
      .getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
        exact: true,
      })
      .click();
    const form = header.getByRole("form", { name: ru.handover.title });
    await form
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .check();
    const note = form.getByRole("textbox", { name: ru.handover.ownerNote });
    const draft = "Сначала проверить выгрузку за декабрь.";
    await note.fill(draft);

    await projectTab(page, "Агенты").click();
    await expect(start(page, tab)).toBeVisible();
    await page.getByRole("heading", { name: "Агенты", exact: true }).click();
    await projectTab(page, "Терминалы").click();
    // Open the same terminal on a fresh page so the form has to recover the saved draft.
    const address = new URL(page.url());
    address.searchParams.set("terminal", tab.id);
    await page.goto(address.href);
    await expect(
      note,
      "the replacement draft survives a press in Agents",
    ).toHaveValue(draft);
    await page
      .getByRole("heading", { name: "Платёжный шлюз", exact: true })
      .click();
    await expect(form).toBeHidden();
  },
);

test(
  "leaving Terminals closes the permission panel",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик", true);
    await open(page, [tab]);
    await opener(page, tab).click();
    const header = page.locator(".role-tab-header");
    await header.getByRole("button", { name: ru.terminal.role.more }).click();
    const name = ru.rolePermission.label;
    await header.getByRole("button", { name, exact: true }).click();
    const panel = header.getByRole("dialog", { name });
    await expect(panel).toBeVisible();

    await projectTab(page, "Агенты").click();
    await projectTab(page, "Терминалы").click();
    await expect(
      panel,
      "leaving Terminals closes the permission panel",
    ).toBeHidden();
  },
);

test(
  "after the announced try failed the row resumes the same session on request",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик", true);
    await open(page, [tab], {
      recovery: { [tab.agent.role_id]: recovery("try_failed", ago(1)) },
      launches: ["started"],
    });
    await expect(state(page, tab)).toHaveText(recoveryText.tryFailed);
    await expect(
      start(page, tab),
      "the failed scheduled try leaves Start available",
    ).toBeEnabled();
    await start(page, tab).click();
    await expect
      .poll(() => starts(page))
      .toMatchObject([
        {
          role_id: tab.agent.role_id,
          expect_generation: tab.generation,
          session: "resume",
        },
      ]);
  },
);

test(
  "a lost sign-in answers at the row and its account action opens the agent's picker",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    const tab = { ...stopped(1, "Разработчик"), state: "lost" as const };
    await open(page, [tab], {
      accounts: signedOutAccounts(mainAccount),
      recovery: { [tab.agent.role_id]: recovery("sign_in") },
      planPreviews: {
        [tab.agent.role_id]: {
          ...planned,
          next: null,
          choice: {
            account_id: mainAccount,
            client: "claude_code",
            applies: true,
            reason: "signed_out",
            retry_at: null,
          },
        },
      },
    });
    await expect(state(page, tab)).toHaveText(
      recoveryText.waitingFor(recoveryText.waitingSignIn(accountName)),
    );
    await expect(
      start(page, tab),
      "lost sign-in leaves Start available",
    ).toBeEnabled();
    await start(page, tab).click();
    const refusal = row(page, tab).getByRole("alert");
    await expect(refusal).toContainText(
      ru.core.launchAccount.reasons.signedOut,
    );
    expect(await starts(page)).toEqual([]);
    await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
    await refusal
      .getByRole("button", { name: ru.core.launchAccount.chooseAnother })
      .click();
    await expect(
      page,
      "the account refusal action routes to the agent tab",
    ).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    await expect(
      page.getByRole("dialog", { name: ru.handover.title }),
    ).toBeVisible();
  },
);

test(
  "a refused chosen account can retry by the plan and answers again at the row",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const next = accounts.find((account) => account.id === nightAccount)!;
    await open(page, [tab], {
      accounts: signedOutAccounts(mainAccount),
      launches: ["no_account"],
      planPreviews: {
        [tab.agent.role_id]: {
          ...planned,
          next: { ...planned.next!, account_id: next.id },
          choice: {
            account_id: mainAccount,
            client: "claude_code",
            applies: true,
            reason: "signed_out",
            retry_at: null,
          },
        },
      },
    });
    await start(page, tab).click();
    const refusal = row(page, tab).getByRole("alert");
    await expect(refusal).toContainText(
      ru.core.launchAccount.reasons.signedOut,
    );
    const byPlan = refusal.getByRole("button", {
      name: ru.core.launchAccount.startByPlan(next.label),
    });
    await expect(byPlan, "the row offers to retry by the plan").toBeEnabled();
    await byPlan.click();
    await expect
      .poll(() => starts(page))
      .toMatchObject([
        {
          role_id: tab.agent.role_id,
          expect_generation: tab.generation,
          by_plan: true,
          expect_account_id: next.id,
        },
      ]);
    await expect(
      refusal,
      "the second refusal stays in the same row",
    ).toContainText(ru.core.errors.no_account!);
    await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
  },
);

test(
  "automatic recovery keeps its announced time and withholds the row action",
  {
    tag: "@nightly-webkit",
  },
  async ({ page }) => {
    const automatic = stopped(1, "Разработчик");
    const manual = stopped(2, "Проверяющий");
    const starting = stopped(3, "Дежурный");
    const next = ahead(90);
    await open(page, [automatic, manual, starting], {
      recovery: {
        [automatic.agent.role_id]: recovery("limit", next),
        [starting.agent.role_id]: { ...recovery("limit"), state: "starting" },
      },
    });
    await expect(state(page, automatic)).toHaveText(
      recoveryText.comesBack.next(next),
    );
    await expect(
      start(page, automatic),
      "scheduled automatic recovery has no Start",
    ).toHaveCount(0);
    await expect(state(page, starting)).toHaveText(
      recoveryText.comesBack.starting,
    );
    await expect(start(page, starting)).toHaveCount(0);
    await expect(start(page, manual)).toBeEnabled();
  },
);

test(
  "the named arrow and Start are separate keyboard stops in roster order",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    await open(page, [tab]);
    const arrow = row(page, tab).getByRole("button", {
      name: ru.control.role.openTabLabel(tab.title),
    });
    await arrow.focus();
    await page.keyboard.press("Tab");
    await expect(start(page, tab)).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(arrow, "the arrow is a separate keyboard stop").toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    expect(await starts(page)).toEqual([]);
  },
);

test(
  "the roster previews only each visible Start session and the agent tab still previews new and resume",
  {
    tag: "@chromium",
  },
  async ({ page }) => {
    const resume = stopped(1, "Разработчик", true);
    const newSession = stopped(2, "Проверяющий");
    const automatic = stopped(3, "Автор документации", true);
    const agents = [resume, newSession, automatic];
    await open(page, agents, {
      recovery: { [automatic.agent.role_id]: recovery("limit") },
      planPreviews: Object.fromEntries(
        agents.map((tab) => [tab.agent.role_id, planned]),
      ),
    });
    const sessions = async (tab: Common_Terminal) =>
      (await planQuestions(page))
        .filter(({ role_id }) => role_id === tab.agent?.role_id)
        .map(({ session }) => session ?? "role");
    await expect(start(page, resume)).toBeEnabled();
    await expect(start(page, newSession)).toBeEnabled();
    const first = {
      resume: await sessions(resume),
      fresh: await sessions(newSession),
      automatic: await sessions(automatic),
    };
    console.log("Roster launch previews", first);
    expect(
      first,
      "the roster asks for only the visible actions' sessions",
    ).toEqual({
      resume: ["resume"],
      fresh: ["new"],
      automatic: [],
    });

    await publishTerminal(page, {
      ...resume,
      generation: resume.generation + 1,
    });
    await expect.poll(() => sessions(resume)).toEqual(["resume", "resume"]);
    expect(await sessions(newSession)).toEqual(["new"]);
    expect(await sessions(automatic)).toEqual([]);

    await opener(page, resume).click();
    await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
    await expect
      .poll(async () => (await sessions(resume)).slice(2).sort(), {
        message: "the tab still previews both launch sessions and the role",
      })
      .toEqual(["new", "resume", "role"]);
  },
);

test(
  "keyboard Start returns focus to its row opener if focus is still at Start",
  { tag: "@webkit" },
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const other = stopped(2, "Автор документации");
    await open(page, [tab, other], {
      launches: ["started", "started"],
      holdRelaunch: true,
    });
    await opener(page, tab).focus();
    await page.keyboard.press("Tab");
    await expect(start(page, tab)).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(start(page, tab)).toBeDisabled();
    await expect(start(page, tab)).toHaveAccessibleDescription(
      ru.terminal.role.busy,
    );
    await expect(
      start(page, tab),
      "a pending Start keeps its keyboard focus",
    ).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(opener(page, tab)).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(
      start(page, tab),
      "a pending Start stays in the row's keyboard order",
    ).toBeFocused();
    await page.keyboard.press("Enter");
    await start(page, tab).dispatchEvent("click");
    expect(
      await heldRelaunches(page, true),
      "a pending roster start sends exactly one request",
    ).toBe(1);
    await expect(start(page, tab)).toHaveCount(0);
    await expect(
      opener(page, tab),
      "keyboard Start leaves focus on its row opener",
    ).toBeFocused();

    await start(page, other).focus();
    await page.keyboard.press("Enter");
    await expect(start(page, other)).toBeDisabled();
    await opener(page, tab).focus();
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(start(page, other)).toHaveCount(0);
    await expect(opener(page, tab)).toBeFocused();
    expect(await starts(page)).toHaveLength(2);
  },
);

test(
  "open stopped rows read only one project plan, including with a local model and an unfinished move",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.clock.install();
    const moving = {
      ...stopped(1, "Разработчик", true),
      restore_limit: { resets_at: ahead(10) },
    };
    const worker = stopped(2, "Проверяющий");
    const localTab = stopped(3, "Разработчик локальной модели");
    const local = {
      ...localTab,
      accounts: [],
      agent: {
        ...localTab.agent,
        client: "open_code2" as const,
        session: { ...localTab.agent.session, client: "open_code2" as const },
        model: "ade-local/work",
      },
    };
    await open(page, [moving, worker, local], {
      accounts: accounts.map((account) =>
        account.id === nightAccount ? { ...account, overage: "none" } : account,
      ),
      localRole: local.agent.role_id,
      launches: [],
      planPreviews: {
        [moving.agent.role_id]: planned,
        [worker.agent.role_id]: planned,
      },
      accountMove: {
        move_id: id(12),
        terminal_id: moving.id,
        role_id: moving.agent.role_id,
        client: "claude_code",
        from_account_id: mainAccount,
        to_account_id: nightAccount,
        trigger: "manual",
        evidence: null,
        vendor_session_id: moving.agent.session.id!,
        state: "waiting_turn_end",
        outcome: null,
        lost: [],
        failure: null,
        created_at: ago(1),
        updated_at: ago(1),
      },
    });
    await opener(page, moving).click();
    await page
      .locator(".role-tab-limit")
      .getByRole("button", {
        name: "Перенести сессию на другой аккаунт…",
        exact: true,
      })
      .click();
    const move = page.getByRole("form", {
      name: "Перенести на другой аккаунт",
    });
    await move.getByRole("button", { name: "Перенести", exact: true }).click();
    await expect
      .poll(async () =>
        (await controlRequests(page)).some(({ op }) => op === "account.move"),
      )
      .toBe(true);
    await expect(move).toBeHidden();
    // The full terminal header can still poll its own move when the tab is hidden.
    // Select the PM so any further move reads would come from stopped rows.
    await page.locator(`[data-terminal="${pm.id}"]`).click();

    const observed = [
      "account.list",
      "account.project.get",
      "account.move.get",
      "account.plan.get",
    ];
    const reads = async (after: number) =>
      (await controlRequests(page))
        .slice(after)
        .map(({ op }) => op)
        .filter((op) => observed.includes(op));
    // The Terminals tab can defer its plan read for up to 500 ms on open.
    // Run that timer before taking the count, then hold the clock through the click.
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
    const leftAt = (await controlRequests(page)).length;
    await projectTab(page, "Обзор").click();
    await page.clock.resume();
    // The limits on Overview read the plan once as their page opens.
    await expect
      .poll(() => reads(leftAt), { message: "Overview reads the plan once" })
      .toEqual(["account.plan.get"]);
    const closedAt = (await controlRequests(page)).length;
    await page.clock.runFor(1250);
    expect(
      await reads(closedAt),
      "the closed roster sends no account reads",
    ).toEqual([]);

    const openedAt = (await controlRequests(page)).length;
    await projectTab(page, "Агенты").click();
    await expect(start(page, local)).toBeVisible();
    await expect(start(page, moving)).toBeVisible();
    await page.clock.runFor(1250);
    expect(
      await reads(openedAt),
      "the open roster reads one plan and no lists, shares or moves",
    ).toEqual(["account.plan.get"]);
  },
);

async function expectWholeRowWords(shown: Locator, container = ".roster-item") {
  await expect(shown).toBeVisible();
  const faults = await shown.evaluate((element, container) => {
    const clipping = new Map<Element, boolean>();
    for (let box: Element | null = element; box; box = box.parentElement) {
      const { overflowX, overflowY } = getComputedStyle(box);
      clipping.set(box, overflowX !== "visible" || overflowY !== "visible");
      if (box.matches(container)) break;
    }
    const row = element.closest(container)!.getBoundingClientRect();
    const width = document.documentElement.clientWidth;
    const problems: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
        const range = new Range();
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const [part, split] = range.getClientRects();
        if (
          !part ||
          split ||
          part.left < Math.max(0, row.left) - 0.5 ||
          part.right > Math.min(width, row.right) + 0.5
        ) {
          problems.push(word[0]);
          continue;
        }
        for (const [box, clips] of clipping) {
          if (!clips) continue;
          const room = box.getBoundingClientRect();
          if (part.left < room.left - 0.5 || part.right > room.right + 0.5)
            problems.push(word[0]);
        }
      }
    }
    return problems;
  }, container);
  expect(faults, "the name, state and Start remain whole in the row").toEqual(
    [],
  );
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const)
  test(
    `the stopped row keeps its long name, stop reason and Start whole at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "phone card, minimum desktop window, and wide roster table use different space",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height });
      const long = {
        ...stopped(1, longName),
        waits: { id: "limit_reset:1", reason: "limit_reset", since: ago(5) },
      } satisfies Common_Terminal;
      const refused = stopped(2, "Проверяющий");
      const failed = stopped(3, "Автор документации");
      const signedOut = stopped(4, "Дежурный разработчик");
      const automatic = stopped(5, "Разработчик интеграций");
      await open(page, [long, refused, failed, signedOut, automatic], {
        accounts: signedOutAccounts(nightAccount).map((account) =>
          account.id === includedAccount.id ? includedAccount : account,
        ),
        launches: ["started"],
        holdRelaunch: true,
        planPreviews: {
          [long.agent.role_id]: planned,
          [refused.agent.role_id]: {
            ...planned,
            next: null,
            choice: {
              account_id: mainAccount,
              client: "claude_code",
              applies: true,
              reason: "ceiling_reached",
              retry_at: null,
            },
          },
          [failed.agent.role_id]: planned,
          [signedOut.agent.role_id]: planned,
        },
        recovery: {
          [failed.agent.role_id]: recovery("try_failed"),
          [signedOut.agent.role_id]: {
            ...recovery("sign_in"),
            waiting_account_id: nightAccount,
          },
          [automatic.agent.role_id]: recovery("limit"),
        },
      });
      const frame = async (name: string, of: Locator) => {
        await of.evaluate((element) =>
          element.scrollIntoView({ block: "center" }),
        );
        await shot(page, {
          path: info.outputPath(`ade-887-ru-${width}-${name}.png`),
          animations: "disabled",
        });
      };
      await expect(state(page, long)).toHaveText(
        ru.terminal.role.limitWasReset,
      );
      await expect(start(page, long)).toBeEnabled();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expectWholeRowWords(
        row(page, long).locator(".agent-row-name-text"),
      );
      await expectWholeRowWords(
        state(page, long).locator(":scope > span:last-child"),
      );
      await expectWholeRowWords(
        start(page, long).locator(".role-action-label"),
      );
      const sharesLine = await row(page, long).evaluate((item) => {
        const opener = item.querySelector(".agent-row")!;
        const start = item.querySelector(".roster-start button")!;
        // Read the applied layout before comparing the rendered controls.
        const grid = getComputedStyle(item).gridTemplateColumns;
        const startColumn = getComputedStyle(start).gridColumnStart;
        const arrow = opener.getBoundingClientRect();
        const button = start.getBoundingClientRect();
        return (
          grid.split(" ").length > 1 &&
          startColumn === "2" &&
          button.left >= arrow.right - 0.5 &&
          button.top < arrow.bottom
        );
      });
      expect(
        sharesLine,
        "only the wide layout places Start alongside the opener",
      ).toBe(width === 1440);
      if (width === 1440) {
        const divider = await row(page, long).evaluate((item) => {
          const heading = item
            .closest(".roster-table")!
            .querySelector(".roster-columns")!;
          const headingStyle = getComputedStyle(heading);
          return {
            hasBorder: parseFloat(headingStyle.borderBlockEndWidth) > 0,
            rightGap: Math.abs(
              heading.getBoundingClientRect().right -
                item.getBoundingClientRect().right,
            ),
          };
        });
        expect(divider.hasBorder).toBe(true);
        expect(
          divider.rightGap,
          "the live table divider ends at the row edge",
        ).toBeLessThan(1);
      }
      await frame("stopped", row(page, long));

      await start(page, failed).scrollIntoViewIfNeeded();
      await expectWholeRowWords(
        state(page, failed).locator(":scope > span:last-child"),
      );
      await frame("failed-try", row(page, failed));
      await expect(state(page, signedOut)).toContainText("входа в аккаунт");
      await frame("sign-in-lost", row(page, signedOut));
      await expect(start(page, automatic)).toHaveCount(0);
      const automaticName = row(page, automatic).locator(
        ".agent-row-name-text",
      );
      await expectWholeRowWords(automaticName);
      // WebKit's Range rectangles can fit even while an ellipsis hides letters.
      const clipped = await automaticName.evaluate(
        (name) =>
          getComputedStyle(name).overflowX !== "visible" &&
          name.scrollWidth > name.clientWidth,
      );
      expect(clipped, "the automatic-return name fits without ellipsis").toBe(
        false,
      );
      await frame("automatic-return", row(page, automatic));

      await start(page, refused).click();
      const refusal = row(page, refused).getByRole("alert");
      await expect(refusal).toContainText(
        ru.core.launchAccount.reasons.ceiling,
      );
      await frame("refusal", row(page, refused));

      await start(page, long).click();
      await expect(start(page, long)).toBeDisabled();
      await expect(row(page, long).getByRole("status")).toBeVisible();
      await frame("after-press", row(page, long));
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(opener(page, long)).toHaveAttribute(
        "data-state",
        "waiting_input",
      );
    },
  );

for (const width of [1024, 1200, 1440]) {
  test(
    `a hand-started agent leaves room for the stopped row and Start at ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "desktop cards with one and two rails, and the wide table with an adoption column",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: 900 });
      const long = {
        ...stopped(1, longName),
        waits: { id: "limit_reset:1", reason: "limit_reset", since: ago(5) },
      } satisfies Common_Terminal;
      const standalone = {
        ...pm,
        id: id(98),
        position: 2,
        agent: undefined,
        title: "Терминал",
        title_user: null,
        hand_session: {
          client: "claude_code",
          account_id: mainAccount,
          session_id: id(99),
        },
      } satisfies Common_Terminal;
      await open(page, [long], {
        standalone,
        planPreviews: { [long.agent.role_id]: planned },
      });
      const item = row(page, long);
      const hand = page.locator(".agent-row-standalone");
      await expect(hand).toBeVisible();
      await expect(start(page, long)).toBeEnabled();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));

      const layout = await item.evaluate((item) => {
        const opener = item.querySelector(".agent-row")!;
        const start = item.querySelector(".roster-start button")!;
        const table = item.closest(".roster-table")!;
        const hand = table.querySelector(".agent-row-standalone")!;
        const adopt = hand.querySelector(".agent-row-adopt")!;
        const columns = getComputedStyle(item).gridTemplateColumns.split(" ");
        const mode = getComputedStyle(opener).gridTemplateColumns;
        const handMode = getComputedStyle(hand).gridTemplateColumns;
        const startColumn = getComputedStyle(start).gridColumnStart;
        const adoptColumn = getComputedStyle(adopt).gridColumnStart;
        const row = opener.getBoundingClientRect();
        const button = start.getBoundingClientRect();
        const standalone = hand.getBoundingClientRect();
        const adoption = adopt.getBoundingClientRect();
        return {
          below: columns.length === 1 && button.top >= row.bottom - 0.5,
          beside:
            columns.length > 1 &&
            startColumn === "2" &&
            button.left >= row.right - 0.5 &&
            button.top < row.bottom,
          aligned:
            Math.abs(row.right - standalone.right) < 0.5 && mode === handMode,
          adoptionFits:
            adoptColumn !== "" &&
            adoption.left >= standalone.left - 0.5 &&
            adoption.right <= standalone.right + 0.5,
        };
      });
      if (width === 1440)
        expect(
          layout,
          "the mixed table keeps its columns aligned above Start",
        ).toMatchObject({
          below: true,
          aligned: true,
          adoptionFits: true,
        });
      else
        expect(
          layout,
          "the mixed card keeps Start beside the opener",
        ).toMatchObject({
          beside: true,
          adoptionFits: true,
        });
      await expectWholeRowWords(item.locator(".agent-row-name-text"));
      await expectWholeRowWords(
        state(page, long).locator(":scope > span:last-child"),
      );
      await expectWholeRowWords(
        start(page, long).locator(".role-action-label"),
      );
      await item.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-887-ru-mixed-${width}.png`),
        animations: "disabled",
      });
    },
  );
}

test(
  "the stopped row and tab show one start progress message while the request waits",
  { tag: "@webkit" },
  async ({ page }) => {
    const rosterAgent = stopped(1, "Разработчик");
    const tabAgent = stopped(2, "Проверяющий");
    await open(page, [rosterAgent, tabAgent], {
      launches: ["started", "started"],
      holdRelaunch: true,
    });
    const busy = ru.terminal.role.busy;
    const progress = "Запускаем агента…";

    const control = start(page, rosterAgent);
    await control.click();
    const pendingRow = row(page, rosterAgent);
    await expect(
      pendingRow.locator(".core-progress"),
      "stopped Start says that the agent is starting",
    ).toHaveText(progress);
    await expect(
      pendingRow.locator(".roster-start small").filter({ hasText: busy }),
      "the busy reason is available without duplicating visible progress",
    ).toHaveClass("visually-hidden");
    await expect(control).toHaveAccessibleDescription(busy);
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(control).toHaveCount(0);

    await opener(page, tabAgent).click();
    const tabStart = page.locator(".stopped-role").getByRole("button", {
      name: ru.terminal.role.start,
      exact: true,
    });
    await tabStart.click();
    const terminal = page.locator(".project-terminals:visible");
    await expect(terminal.locator(".core-progress")).toHaveText(progress);
    await expect(
      tabStart.locator("..").locator("small").filter({ hasText: busy }),
    ).toHaveClass("visually-hidden");
    await expect(tabStart).toHaveAccessibleDescription(busy);
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(tabStart).toHaveCount(0);
  },
);

test(
  "a change to a running agent still describes the session change",
  { tag: "@chromium" },
  async ({ page }) => {
    const role = ru.terminal.role;
    await open(page, [], { launches: ["started"], holdRelaunch: true });
    await opener(page, pm).click();
    const header = page.locator(".role-tab-header");
    await header.getByRole("button", { name: role.more }).click();
    await header.getByRole("button", { name: role.newSession }).click();
    await page
      .getByRole("group", { name: role.confirmRunning })
      .getByRole("button", { name: role.confirmYes(role.newSession) })
      .click();
    await expect(
      page.locator(".project-terminals .core-progress"),
      "a running agent keeps the session-change progress words",
    ).toHaveText("Меняем сессию агента…");
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    expect(await heldRelaunches(page, true)).toBe(1);
  },
);

test(
  "the start hint yields to its refusal and returns when it clears in the row and tab",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const tab = stopped(1, "Разработчик");
    const accountWords = ru.core.launchAccount;
    const hint = "Нажмите, чтобы отдать выбор adehq или сменить аккаунт.";
    await open(page, [tab], {
      planPreviews: {
        [tab.agent.role_id]: {
          ...planned,
          next: null,
          choice: {
            account_id: mainAccount,
            client: "claude_code",
            applies: true,
            reason: "ceiling_reached",
            retry_at: null,
          },
        },
      },
    });
    const rosterHint = row(page, tab).getByText(hint, { exact: false });
    const rosterRefusal = row(page, tab).getByRole("alert");
    await expect(rosterHint).toBeVisible();
    await start(page, tab).click();
    await expect(rosterRefusal).toContainText(accountWords.reasons.ceiling);
    await expect(
      rosterHint,
      "the row hides the start hint beside its refusal",
    ).toHaveCount(0);
    await rosterRefusal
      .getByRole("button", { name: accountWords.chooseAnother })
      .click();
    const picker = page.getByRole("dialog", { name: ru.handover.title });
    await expect(picker).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(picker).toBeHidden();
    await projectTab(page, "Агенты").click();
    await expect(rosterRefusal).toHaveCount(0);
    await expect(rosterHint).toBeVisible();

    await opener(page, tab).click();
    const tabHint = page.locator("[data-launch-account]");
    const tabRefusal = page.locator(".stopped-answer").getByRole("alert");
    await expect(tabHint).toContainText(hint);
    await page
      .locator(".stopped-role")
      .getByRole("button", { name: ru.terminal.role.start, exact: true })
      .click();
    await expect(tabRefusal).toContainText(accountWords.reasons.ceiling);
    await expect(tabHint).toHaveCount(0);
    await shot(page, { path: info.outputPath("ade-1226-ru-1440-refusal.png") });
    await tabRefusal
      .getByRole("button", { name: accountWords.chooseAnother })
      .click();
    await expect(picker).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(picker).toBeHidden();
    await expect(tabRefusal).toHaveCount(0);
    await expect(tabHint).toContainText(hint);
  },
);

for (const stale of [true, false]) {
  test(
    `the restart menu ${stale ? "checks old charge evidence early and one press shows the wait" : "leaves a fresh charge reading alone"}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await page.setViewportSize({ width: 1200, height: 800 });
      const tab = stopped(1, "Проверяющий доплату");
      const checked = stale
        ? ago(6)
        : new Date(Date.now() - 60_000).toISOString();
      const account: Common_Account = {
        ...includedAccount,
        overage: stale ? "unknown" : "none",
        extra_charges: {
          ...(stale
            ? {}
            : { source: "claude_usage" as const, checked_at: checked }),
          last_known: {
            overage: "none",
            source: "claude_usage",
            checked_at: checked,
            check_failed: false,
          },
        },
      };
      const preview = stale
        ? {
            ...planned,
            next: null,
            reason: "no_account",
            skipped: [{ account_id: account.id, reason: "metered" }],
          }
        : planned;
      await open(page, [tab], {
        accounts: [account, ...accounts.slice(1)],
        planPreviews: { [tab.agent.role_id]: preview },
        launches: ["started"],
        holdRelaunch: true,
      });
      await opener(page, tab).click();
      await expect(page).toHaveURL(/[?&]tab=terminals(?:&|$)/);
      const section = page.locator(".terminal-head");
      const button = page.locator(".stopped-role .role-tab-action > button");
      await expect(button).toBeEnabled();
      const reads = async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "account.read_limits")
          .map(({ args }) => args.account_id);
      expect(await reads()).toEqual([]);

      const more = section.locator(".role-tab-more");
      await more.click();
      const menu = section.locator(".role-tab-menu");
      await expect(menu).toBeVisible();
      if (stale) await expect.poll(reads).toEqual([account.id]);
      else expect(await reads()).toEqual([]);
      await more.click();
      await expect(menu).toBeHidden();
      await button.click();
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      if (stale)
        await expect(button).toContainText(
          ru.core.launchAccount.checkingCharges,
        );
      else
        await expect(button).not.toContainText(
          ru.core.launchAccount.checkingCharges,
        );
      await button.dispatchEvent("click");
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(
        page.getByText(ru.core.launchAccount.checkingCharges, { exact: true }),
      ).toHaveCount(0);
      expect(await starts(page)).toHaveLength(1);
      expect(await reads()).toEqual(stale ? [account.id] : []);
    },
  );
}

test(
  "a stopped roster row shows launch progress when its charge check confirms no extra charges",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.clock.install();
    await addLateAnswers(page);
    const tab = stopped(1, "Проверяющий доплату");
    const account: Common_Account = { ...includedAccount, overage: "unknown" };
    const other = accounts.find(({ id }) => id === nightAccount)!;
    await open(page, [tab], {
      accounts: [account, other],
      planPreviews: {
        [tab.agent.role_id]: {
          ...planned,
          next: null,
          reason: "metered",
          skipped: [{ account_id: account.id, reason: "metered" }],
          charge_check: { account_id: account.id },
        },
      },
      launches: ["started"],
      holdRelaunch: true,
    });
    const button = start(page, tab);
    const progress = row(page, tab).getByRole("status");
    await expect(button).toBeEnabled();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
    await button.dispatchEvent("click");
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    await expect(button).toContainText(ru.core.launchAccount.checkingCharges);
    await expect(progress).toHaveCount(0);

    const checkedAt = await page.evaluate(() => new Date().toISOString());
    const confirmed = (item: Common_Account): Common_Account => ({
      ...item,
      overage: "none",
      extra_charges: {
        source: "claude_usage",
        checked_at: checkedAt,
        last_known: {
          overage: "none",
          source: "claude_usage",
          checked_at: checkedAt,
          check_failed: false,
        },
      },
    });
    await updateAccount(page, confirmed(other));
    await page.clock.runFor(100);
    await expect(button).toContainText(ru.core.launchAccount.checkingCharges);
    await expect(progress).toHaveCount(0);

    await answerWith(page, "account.plan.preview", planned);
    await updateAccount(page, confirmed(account));
    await page.clock.runFor(100);
    await expect(
      progress,
      "the confirmed answer reveals launch progress",
    ).toHaveText(ru.terminal.startingRole);
    await expect(button).not.toContainText(
      ru.core.launchAccount.checkingCharges,
    );
    await expect(button).toBeDisabled();
    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(button).toHaveCount(0);
  },
);

test(
  "a stopped tab names the charge check only when the plan says it alone is due",
  { tag: "@nightly-webkit" },
  async ({ context }) => {
    for (const chargeOnly of [false, true]) {
      const page = await context.newPage();
      const tab = stopped(1, "Проверяющий доплату");
      const account: Common_Account = {
        ...includedAccount,
        overage: "possible",
        extra_charges: {
          source: "claude_usage",
          checked_at: ago(6),
          last_known: {
            overage: "possible",
            source: "claude_usage",
            checked_at: ago(6),
          },
        },
      };
      await open(page, [tab], {
        accounts: [account],
        planPreviews: {
          [tab.agent.role_id]: {
            ...planned,
            next: null,
            reason: "metered",
            skipped: [{ account_id: account.id, reason: "metered" }],
            ...(chargeOnly ? { charge_check: { account_id: account.id } } : {}),
          },
        },
        launches: ["started"],
        holdRelaunch: true,
      });
      await opener(page, tab).click();
      const stoppedTab = page.locator(".stopped-role");
      const button = stoppedTab.locator(".role-tab-action > button");
      const hint = page.getByText(
        "Автоматически: доплату проверим при запуске",
        {
          exact: true,
        },
      );
      await expect(button).toBeEnabled();
      if (!chargeOnly) {
        await expect(hint).toHaveCount(0);
        await page.close();
        continue;
      }
      await expect(hint).toBeVisible();
      await button.click();
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      await expect(button).toContainText(ru.core.launchAccount.checkingCharges);
      await expect(
        page.getByText(ru.terminal.startingRole, { exact: true }),
      ).toHaveCount(0);
      await heldRelaunches(page, true);
      await page.close();
    }
  },
);

test(
  "ADE-1008 in the list of all projects a start says one thing at a time while extra charges are checked",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.clock.install();
    await addLateAnswers(page);
    const tab = {
      ...stopped(1, "Проверяющий доплату"),
      state: "lost" as const,
    };
    const account: Common_Account = { ...includedAccount, overage: "unknown" };
    await open(
      page,
      [tab],
      {
        accounts: [account, ...accounts.slice(1)],
        planPreviews: {
          [tab.agent.role_id]: {
            ...planned,
            next: null,
            reason: "metered",
            skipped: [{ account_id: account.id, reason: "metered" }],
            charge_check: { account_id: account.id },
          },
        },
        launches: ["started"],
        holdRelaunch: true,
      },
      "common list",
    );
    const list = page.locator(".global-roster");
    const button = list
      .locator(".roster-item")
      .filter({ has: page.getByText(tab.title, { exact: true }) })
      .locator(".global-roster-relaunch")
      .getByRole("button");
    const line = list.locator(".core-progress");
    const checking = ru.core.launchAccount.checkingCharges;
    await expect(button).toHaveText(ru.terminal.role.newSession);
    await expect(button).toBeEnabled();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
    await button.dispatchEvent("click");
    await expect.poll(() => heldRelaunches(page)).toBe(1);

    await expect(button, "the pressed button says the check").toHaveText(
      checking,
    );
    await expect(line, "a second line beside the button").toHaveCount(0);
    await page.clock.runFor(2_100);
    await expect(button).toHaveText(checking);
    await expect(line, "a late line beside the button").toHaveCount(0);
    await expect(
      list.locator(".role-action-reason"),
      "a reason drawn beside the button",
    ).toHaveCount(0);
    await expect(button).toHaveAccessibleDescription(ru.terminal.role.busy);
    await expect(
      list.getByText(ru.core.launchAccount.byPlanChargeCheck),
    ).toHaveCount(0);
    await button.scrollIntoViewIfNeeded();
    await shot(page, { path: info.outputPath("all-projects-charges-390.png") });

    const checkedAt = await page.evaluate(() => new Date().toISOString());
    const answer = {
      overage: "none",
      source: "claude_usage",
      checked_at: checkedAt,
    } as const;
    await answerWith(page, "account.plan.preview", planned);
    await updateAccount(page, {
      ...account,
      overage: "none",
      extra_charges: {
        source: answer.source,
        checked_at: checkedAt,
        last_known: { ...answer, check_failed: false },
      },
    });
    await page.clock.runFor(100);
    await expect(line, "one line after the check").toHaveCount(1);
    await expect(line).toContainText(
      ru.terminal.startingRole.replace(/…$/, ""),
    );
    await expect(line).toContainText(ru.terminal.startLate);
    await expect(button).not.toHaveText(checking);
    await shot(page, { path: info.outputPath("all-projects-late-390.png") });
    expect(await heldRelaunches(page, true)).toBe(1);
    expect(await starts(page)).toHaveLength(1);
  },
);

test(
  "ADE-1008 nothing is checked and nothing is late while a start asks the person",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.clock.install();
    const tab = {
      ...stopped(1, "Проверяющий доплату"),
      state: "lost" as const,
    };
    const account: Common_Account = { ...includedAccount, overage: "unknown" };
    const readAt = "2026-12-27T07:00:00.000Z";
    await open(
      page,
      [tab],
      {
        accounts: [account, ...accounts.slice(1)],
        planPreviews: {
          [tab.agent.role_id]: {
            ...planned,
            next: null,
            reason: "metered",
            skipped: [{ account_id: account.id, reason: "metered" }],
            charge_check: { account_id: account.id },
          },
        },
        launches: ["started"],
        holdRelaunch: true,
        fullLimit: { account: account.id, readAt, mayChargeExtra: true },
      },
      "common list",
    );
    const list = page.locator(".global-roster");
    const button = list
      .locator(".roster-item")
      .filter({ has: page.getByText(tab.title, { exact: true }) })
      .locator(".global-roster-relaunch")
      .getByRole("button");
    const line = list.locator(".core-progress");
    const checking = ru.core.launchAccount.checkingCharges;
    const question = page.locator(".full-limit-dialog[open]");
    await expect(button).toHaveText(ru.terminal.role.newSession);
    await expect(button).toBeEnabled();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
    await button.dispatchEvent("click");
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    await expect(button).toHaveText(checking);
    await page.clock.runFor(1_000);

    expect(await heldRelaunches(page, true)).toBe(1);
    await expect(question).toBeVisible();
    await expect(button, "the check goes on under the question").not.toHaveText(
      checking,
    );
    await page.clock.runFor(2_100);
    await expect(line, "a line under the question").toHaveCount(0);
    await shot(page, { path: info.outputPath("question-charges-390.png") });

    await question
      .getByRole("button", { name: ru.core.launchAccount.fullLimit.start })
      .click();
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    await expect(question).toHaveCount(0);
    await expect(button, "the old check comes back").not.toHaveText(checking);
    await expect(line, "late at once after the answer").toHaveText(
      ru.terminal.startingRole,
    );
    await page.clock.runFor(2_100);
    await expect(line).toContainText(ru.terminal.startLate);
    expect(await heldRelaunches(page, true)).toBe(1);
    expect((await starts(page))[1]).toMatchObject({
      confirm_full_limit: { read_at: readAt, confirm_extra_charge: true },
    });
  },
);

for (const width of [390, 1200])
  test(
    `ADE-1008 a start that takes long says that it goes on by itself, ${width}`,
    { tag: "@chromium" },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: 844 });
      await page.clock.install();
      const tab = stopped(1, "Разработчик");
      await open(page, [tab], { launches: ["started"], holdRelaunch: true });
      await expect(start(page, tab)).toBeEnabled();
      await page.clock.pauseAt(
        (await page.evaluate(() => Date.now())) + 60_000,
      );
      const line = row(page, tab).locator(".core-progress");

      await start(page, tab).click();
      await expect(line).toHaveText(ru.terminal.startingRole);
      await page.clock.runFor(1_900);
      await expect(line).toHaveText(ru.terminal.startingRole);
      await page.clock.runFor(200);
      await expect(line).toContainText(ru.terminal.startLate);
      await expect(line).toBeInViewport({ ratio: 1 });
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth - window.innerWidth,
        ),
        "the line makes the page no wider",
      ).toBeLessThanOrEqual(0);
      await shot(page, { path: info.outputPath(`start-late-${width}.png`) });

      await start(page, tab).dispatchEvent("click");
      await page.clock.resume();
      expect(
        await heldRelaunches(page, true),
        "a press while the start is prepared sends nothing",
      ).toBe(1);
      await expect(start(page, tab)).toHaveCount(0);
      await expect(line).toHaveCount(0);
      expect(await starts(page)).toHaveLength(1);
    },
  );

test(
  "ADE-1008 a start that takes long goes on while the person looks at another project",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 844 });
    await page.clock.install();
    const tab = stopped(1, "Разработчик");
    await open(page, [tab], { launches: ["started"], holdRelaunch: true });
    await expect(start(page, tab)).toBeEnabled();
    await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 60_000);
    const line = row(page, tab).locator(".core-progress");
    const card = (projectId: string) =>
      page.locator(`.project-item[data-project-id="${projectId}"]`);

    await start(page, tab).click();
    await expect(line).toHaveText(ru.terminal.startingRole);
    await card(singleProject.id).click();
    await expect(card(singleProject.id)).toHaveAttribute(
      "aria-current",
      "page",
    );
    await expect(row(page, tab), "the other project is open").toHaveCount(0);
    await page.clock.runFor(2_100);
    await card(teamId).click();
    await expect(
      line,
      "the row still says that the start goes on",
    ).toContainText(ru.terminal.startLate);

    await start(page, tab).dispatchEvent("click");
    await page.clock.resume();
    expect(
      await heldRelaunches(page, true),
      "a press after the way back sends nothing",
    ).toBe(1);
    await expect(start(page, tab)).toHaveCount(0);
    await expect(line).toHaveCount(0);
    expect(await starts(page), "one start in all").toHaveLength(1);
  },
);

for (const width of [390, 1440]) {
  test(`ADE-1133 the stopped agent names whose permission it needs at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const tab = stopped(1, "Разработчик");
    await open(page, [tab], {
      accounts,
      recovery: {
        [tab.agent.role_id]: {
          ...recovery("claude_copy_approval"),
          waiting_account_id: nightAccount,
          next_check_at: null,
        },
      },
    });
    const line = state(page, tab);
    const full =
      "Ждёт вашего разрешения перенести разговор на «Claude, ночной»";
    await expect(line.locator("[title]")).toHaveAttribute("title", full);
    await expect(line).toHaveText(
      width === 390 ? full : "Ждёт вашего разрешения",
      { useInnerText: true },
    );
    await page.evaluate(() => document.fonts.ready);
    await line.evaluate((element) =>
      element.scrollIntoView({ block: "center" }),
    );
    await shot(page, {
      path: info.outputPath(`ade-1133-agents-ru-${width}.png`),
      animations: "disabled",
    });
  });
}

for (const entry of ["roster", "palette"] as const) {
  for (const payer of ["picked", "stale"] as const) {
    test(`Waiting role Start from the ${entry} keeps the ${payer} account`, async ({
      page,
    }) => {
      const role = roles[0]!;
      const witness: typeof role = {
        ...roles[1]!,
        terminal_id: null,
        state: "never_started",
        control: {
          ...roles[1]!.control!,
          started_by: { kind: "owner" },
          launch: null,
        },
      };
      const accountA = includedAccount;
      const accountB = {
        ...accounts.find(({ id }) => id === nightAccount)!,
        overage: "none" as const,
      };
      const emptyPlan = {
        ...planned,
        next: null,
        reason: "no_eligible_option",
      };
      const nextPlan = {
        ...planned,
        next: { ...planned.next!, account_id: accountB.id },
      };
      const picked = payer === "picked";
      await page.setViewportSize({ width: 1200, height: 960 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await addLateAnswers(page);
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [accountA, accountB],
        roles: picked ? [role, witness] : [role],
        terminals: [pm],
        launches: ["started"],
        planPreviews: picked
          ? { [role.id]: emptyPlan, [witness.id]: emptyPlan }
          : { [role.id]: planned },
      });
      await page.goto(`/?project=${teamId}&tab=agents`);

      const words = ru.core.launchAccount;
      const waiting = page.locator(
        `.agent-row-waiting[data-role-key="${role.key}"]`,
      );
      const start = waiting.getByRole("button", {
        name: startText.start(role.title),
        exact: true,
      });
      if (picked) {
        await answerWith(page, "account.resolve", {
          account: accountB,
          binding: {
            client: accountB.client,
            account_id: accountB.id,
            resolved_by: "explicit",
          },
        } satisfies Result<"account.resolve">);
        const account = waiting.getByRole("combobox", {
          name: ru.wizard.core.pickAccount,
          exact: true,
        });
        await account.click();
        await page
          .getByRole("option", { name: accountB.label, exact: true })
          .click();
        await expect(start).toBeEnabled();
        await answerWith(page, "account.plan.preview", planned);
        await updateAccount(page, { ...accountA, updated_at: ago(0) });
        // The second row shows the refreshed plan while the first retains the pick.
        await expect(
          page.locator(`.agent-row-waiting[data-role-key="${witness.key}"]`),
        ).toContainText(words.newByPlan(accountA.label));
        await expect(account).toHaveText(accountB.label);
      } else {
        await expect(waiting).toContainText(words.newByPlan(accountA.label));
        await holdAnswers(page, "account.plan.preview");
        await answerWith(page, "account.plan.preview", nextPlan);
        await updateAccount(page, { ...accountB, updated_at: ago(0) });
        await answerIsLate(page);
        await expect(waiting).toContainText(words.newByPlan(accountA.label));
        // Keep the fixture's normal start path for a request with no expectation.
        // A request pinned to A gets the core's conflict while the new preview is in flight.
        await page.evaluate(
          ({ from, to }) => {
            const fixture = window as unknown as {
              __TAURI_INTERNALS__: {
                invoke: (command: string, payload: unknown) => Promise<unknown>;
              };
              ADE_CONTROL_REQUESTS: { op: string; args: unknown }[];
              ADE_LATE_ANSWERS: { publish: (frame: object) => void };
            };
            const bridge = fixture.__TAURI_INTERNALS__;
            const invoke = bridge.invoke.bind(bridge);
            const decoder = new TextDecoder();
            bridge.invoke = (command, payload) => {
              if (command === "core_send") {
                const frame = JSON.parse(
                  decoder.decode((payload as Uint8Array).subarray(1)),
                ) as {
                  t: string;
                  id: number;
                  op?: string;
                  args?: { expect_account_id?: string };
                };
                if (
                  frame.t === "req" &&
                  frame.op === "agent.start" &&
                  frame.args?.expect_account_id === from
                ) {
                  fixture.ADE_CONTROL_REQUESTS.push({
                    op: frame.op,
                    args: frame.args,
                  });
                  fixture.ADE_LATE_ANSWERS.publish({
                    t: "res",
                    id: frame.id,
                    ev: 1,
                    ok: false,
                    error: {
                      code: "conflict",
                      message: "The account changed since it was shown",
                      retryable: true,
                      admitted: false,
                      details: {
                        reason: "account_changed",
                        expected_account_id: from,
                        account_id: to,
                      },
                    },
                  });
                  return Promise.resolve(null);
                }
              }
              return invoke(command, payload);
            };
          },
          { from: accountA.id, to: accountB.id },
        );
      }

      const requests = async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.start")
          .map(({ args }) => args);
      expect(await requests()).toEqual([]);
      await expect(start).toBeEnabled();
      if (entry === "palette") {
        await page.keyboard.press("Control+K");
        const palette = page.getByRole("dialog", {
          name: ru.shell.palette.title,
        });
        const label = ru.actions.labels.roleStart;
        await palette.getByRole("combobox").fill(label);
        const option = palette.getByRole("option", {
          name: label,
          exact: true,
        });
        await option.click();
        await option.filter({ hasText: role.title }).click();
      } else await start.click();

      await expect.poll(requests).toHaveLength(1);
      const [sent] = await requests();
      expect(sent).toMatchObject({
        role: { key: role.key },
        ...(picked
          ? { account_id: accountB.id, client_chosen: true }
          : { expect_account_id: accountA.id }),
      });
      expect(sent).not.toHaveProperty(
        picked ? "expect_account_id" : "account_id",
      );
      if (!picked) {
        const item = page.locator(".roster-item").filter({ has: waiting });
        await expect(item.getByRole("alert")).toContainText(
          words.changed(accountA.label, accountB.label),
        );
        await releaseAnswers(page);
        await expect(waiting).toContainText(words.newByPlan(accountB.label));
        expect(await requests()).toHaveLength(1);
      }
    });
  }
}

for (const holdPreview of [true, false]) {
  test(`ADE-1234 palette Start focuses the new row ${holdPreview ? "after a held account preview" : "without a held account preview"}`, async ({
    page,
  }) => {
    const role = roles[0]!;
    const terminal = {
      ...pm,
      id: id(106),
      position: 1,
      title: role.title,
      title_user: role.title,
      agent: { ...pm.agent, role_id: role.id, client: role.client },
    } satisfies Common_Terminal;
    const started = {
      role: { ...role, terminal_id: terminal.id, state: "waiting_input" },
      terminal,
    } satisfies Result<"agent.start">;
    await page.setViewportSize({ width: 1200, height: 960 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [includedAccount, ...accounts.slice(1)],
      roles: [role],
      terminals: [pm],
      // Record the request without the fixture creating a different role ID.
      // This case supplies the success reply and publishes the saved role's tab.
      launches: ["no_account"],
      planPreviews: { [role.id]: planned },
    });
    await page.goto(`/?project=${teamId}&tab=agents`);

    const waiting = page.locator(
      `.agent-row-waiting[data-role-key="${role.key}"]`,
    );
    const start = waiting.getByRole("button", {
      name: startText.start(role.title),
      exact: true,
    });
    const shownAccount = ru.core.launchAccount.newByPlan(includedAccount.label);
    await expect(waiting).toContainText(shownAccount);
    await answerWith(page, "agent.start", started);
    if (holdPreview) {
      await holdAnswers(page, "account.plan.preview");
      await updateAccount(page, { ...includedAccount, updated_at: ago(0) });
      await answerIsLate(page);
      await expect(waiting).toContainText(shownAccount);
    }
    await expect(start).toBeEnabled();

    const requests = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.start");
    expect(await requests()).toEqual([]);
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", { name: ru.shell.palette.title });
    const label = ru.actions.labels.roleStart;
    await palette.getByRole("combobox").fill(label);
    const options = palette.getByRole("option", { name: label, exact: true });
    await options.click();
    await options.filter({ hasText: role.title }).click();

    await expect
      .poll(requests, {
        message: holdPreview
          ? "one start went out during the account hold"
          : "one start went out",
      })
      .toMatchObject([
        { args: { role: { key: role.key }, expect_account_id: mainAccount } },
      ]);
    if (holdPreview) await answerIsLate(page);
    const newRow = opener(page, terminal);
    await expect(newRow).toHaveCount(0);
    if (holdPreview) await releaseAnswers(page);
    await changeTeam(page, { terminal });
    await publishRole(page, started.role);
    await expect(newRow).toBeVisible();
    await expect(newRow, "the new roster row takes focus").toBeFocused();
    expect(await requests()).toHaveLength(1);
  });
}

for (const outcome of ["cancel", "refuse"] as const) {
  test(
    outcome === "cancel"
      ? "ADE-1234 cancelling palette Start leaves focus alone when another window starts the role"
      : "ADE-1234 clearing a palette Start refusal leaves focus in the new-role draft",
    async ({ page }) => {
      const role = roles[0]!;
      const pmRole = {
        ...role,
        id: pm.agent.role_id,
        key: "pm",
        title: pm.title,
        terminal_id: pm.id,
        client: pm.agent.client,
        state: pm.agent.state,
        control: { ...role.control!, set: "pm" as const },
      };
      const terminal = {
        ...pm,
        id: id(107),
        position: 1,
        title: role.title,
        title_user: role.title,
        agent: { ...pm.agent, role_id: role.id, client: role.client },
      } satisfies Common_Terminal;
      const cancelled = outcome === "cancel";
      await page.setViewportSize({ width: 1200, height: 960 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        accounts: [includedAccount, ...accounts.slice(1)],
        roles: [pmRole, role],
        terminals: [pm],
        launches: [cancelled ? "started" : "no_account"],
        ...(cancelled && {
          fullLimit: { account: mainAccount, readAt: ago(1) },
        }),
        planPreviews: { [role.id]: planned },
      });
      await page.goto(`/?project=${teamId}&tab=agents`);

      const waiting = page.locator(
        `.agent-row-waiting[data-role-key="${role.key}"]`,
      );
      const start = waiting.getByRole("button", {
        name: startText.start(role.title),
        exact: true,
      });
      await expect(waiting).toContainText(
        ru.core.launchAccount.newByPlan(includedAccount.label),
      );
      await expect(start).toBeEnabled();
      const pmRow = opener(page, pm);
      await pmRow.focus();
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", {
        name: ru.shell.palette.title,
      });
      const label = ru.actions.labels.roleStart;
      await palette.getByRole("combobox").fill(label);
      const options = palette.getByRole("option", { name: label, exact: true });
      await options.click();
      await options.filter({ hasText: role.title }).click();

      const requests = async () =>
        (await controlRequests(page)).filter(({ op }) => op === "agent.start");
      await expect
        .poll(requests)
        .toMatchObject([
          { args: { role: { key: role.key }, expect_account_id: mainAccount } },
        ]);
      let focus = pmRow;
      if (cancelled) {
        const question = page.locator(".full-limit-dialog[open]");
        const cancel = question.getByRole("button", {
          name: ru.core.launchAccount.fullLimit.cancel,
          exact: true,
        });
        await expect(cancel).toBeFocused();
        await cancel.click();
        await expect(question).toHaveCount(0);
        await expect(start).toBeEnabled();
        await focus.focus();
      } else {
        const refusal = page
          .locator(".roster-item")
          .filter({ has: waiting })
          .getByRole("alert");
        await expect(refusal).toBeVisible();
        const add = page.getByRole("button", {
          name: ru.team.roster.add,
          exact: true,
        });
        await expect(add).toBeEnabled();
        // Activation via a click alone clears the error without another
        // pointer-down or key-down ending the palette arrival for this test.
        await add.evaluate((button: HTMLButtonElement) => button.click());
        await expect(refusal).toHaveCount(0);
        const form = page.getByRole("form", { name: ru.team.roleForm.title });
        focus = form.getByRole("textbox", { name: ru.team.roleForm.name });
        await focus.focus();
        await page.keyboard.insertText("Проверка");
        await expect(focus).toHaveValue("Проверка");
      }
      await expect(focus).toBeFocused();
      const newRow = opener(page, terminal);
      await expect(newRow).toHaveCount(0);

      // A separate window starts the same saved role after this press ended.
      await changeTeam(page, { terminal });
      await publishRole(page, {
        ...role,
        terminal_id: terminal.id,
        state: "waiting_input",
      });
      await expect(newRow).toBeVisible();
      await page.evaluate(
        () =>
          new Promise<void>((done) =>
            requestAnimationFrame(() => requestAnimationFrame(() => done())),
          ),
      );
      expect(await requests(), "the palette press sends no retry").toHaveLength(
        1,
      );
      await expect(
        focus,
        "the unrelated new row does not take focus",
      ).toBeFocused();
    },
  );
}
