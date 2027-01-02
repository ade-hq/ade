// ADE-413: what a role's header and the rosters say when ADE cannot see the
// agent's work, and the limit of a session that sends no reading. The core is
// the bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  keyAccount,
  mainAccount,
  publishTerminal,
  roles,
  teamId,
  terminals,
  unverified,
  type ControlSetup,
} from "./support/control-core";

type Agent = NonNullable<Common_Terminal["agent"]>;
type Language = "ru" | "en";

const languages = ["ru", "en"] as const;
const widths = [390, 1024, 1200, 1440] as const;
const now = Date.parse("2026-12-10T10:00:00.000Z");
const iso = (at: number) => new Date(at).toISOString();

test.use({ timezoneId: "UTC" });

/** A running role whose client has not reported yet, changed by `agent`. */
function tab(
  index: number,
  agent: Partial<Agent> = {},
  title = `Разработчик ${index + 1}`,
): Common_Terminal {
  const base = terminals[0]!;
  const client = agent.client ?? "claude_code";
  const account = { claude_code: mainAccount, codex: keyAccount }[
    client as "claude_code" | "codex"
  ];
  return {
    ...base,
    id: `01a254bc-f780-7002-8002-5eed0000010${index}`,
    title,
    title_user: title,
    accounts: account
      ? [{ client, account_id: account, resolved_by: "role" }]
      : [],
    agent: {
      ...base.agent!,
      role_id: `01a254bc-f780-7003-8003-5eed0000020${index}`,
      state_since: iso(now - 120_000),
      notes: ["hooks_pending", "session_pending"],
      ...agent,
      session: {
        ...base.agent!.session,
        verification: "pending",
        ...agent.session,
        client,
      },
    },
  };
}

function rolesOf(
  tabs: Common_Terminal[],
  launch: typeof unverified | null = null,
): NonNullable<ControlSetup["roles"]> {
  const base = roles[1]!;
  return tabs.map((item, index) => ({
    ...base,
    id: item.agent!.role_id,
    key: `dev-${index + 1}`,
    title: item.title,
    client: item.agent!.client,
    terminal_id: item.id,
    control: { ...base.control!, launch },
  }));
}

async function open(
  page: Page,
  tabs: Common_Terminal[],
  {
    width = 1440,
    language = "ru",
    launch = null,
    ...setup
  }: {
    width?: number;
    language?: Language;
    launch?: typeof unverified | null;
  } & Partial<ControlSetup> = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: tabs,
    roles: rolesOf(tabs, launch),
    dialogueRead: {
      state: "unavailable",
      client: "claude_code",
      reason: "session_pending",
    },
    ...setup,
  });
}

const rosterUrl = `/?project=${teamId}&tab=agents`;
const globalUrl = "/?section=agents";
const tabUrl = (item: Common_Terminal) =>
  `/?project=${teamId}&tab=terminals&terminal=${item.id}`;

const headerOf = (page: Page) =>
  page.locator(".project-terminals .role-tab-header");
const lineOf = (page: Page) => headerOf(page).locator("[data-hook-status]");
const rosterRow = (page: Page, item: Common_Terminal) =>
  page.locator(`[data-opener="roster:${item.id}"]`);
const globalRow = (page: Page, item: Common_Terminal) =>
  page.locator(`a.agent-row[data-role="${item.agent!.role_id}"]`);

async function frame(page: Page, info: TestInfo, name: string) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()!.width);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-413-${name}.png`),
    animations: "disabled",
  });
}

const work = { ru: "Работа не видна", en: "Work not visible" };

/** Each problem: its binding and the whole text. */
const problems: {
  name: string;
  kind: string;
  agent: Partial<Agent>;
  text: Record<Language, string>;
}[] = [
  {
    name: "off",
    kind: "off",
    agent: { state: "unknown", notes: ["hooks_disabled"] },
    text: {
      ru: "adehq не видит, чем занят агент: в настройках Claude Code выключены хуки. Включите их и перезапустите агента.",
      en: "adehq cannot see what the agent is doing: hooks are off in Claude Code's settings. Turn them on and restart the agent.",
    },
  },
  {
    // The same note, but Qwen Code's settings may not be the cause.
    name: "off-qwen",
    kind: "off",
    agent: { client: "qwen_code", state: "unknown", notes: ["hooks_disabled"] },
    text: {
      ru: "adehq не видит, чем занят агент: Qwen Code работает без хуков adehq. Проверьте настройки Qwen Code и перезапустите агента.",
      en: "adehq cannot see what the agent is doing: Qwen Code runs without the adehq hooks. Check the Qwen Code settings and restart the agent.",
    },
  },
  {
    name: "too_old",
    kind: "too_old",
    agent: { state: "unknown", notes: ["unsupported_version"] },
    text: {
      ru: "adehq не видит, чем занят агент: версия Claude Code слишком старая или не определена. Обновите Claude Code и перезапустите агента.",
      en: "adehq cannot see what the agent is doing: the Claude Code version is too old or unknown. Update Claude Code and restart the agent.",
    },
  },
  {
    name: "not_approved",
    kind: "not_approved",
    agent: {
      client: "codex",
      state: "unknown",
      notes: ["session_pending", "hooks_pending"],
    },
    text: {
      ru: "adehq не видит, чем занят агент: Codex не подтвердил хуки adehq. Введите /hooks в терминале агента, включите хуки и подтвердите доверие. Если сообщение уже отправлено, начните после этого новую сессию. Если хуков adehq нет в списке, обновите Codex до версии 0.178 или новее и перезапустите агента.",
      en: "adehq cannot see what the agent is doing: Codex has not approved adehq's hooks. Type /hooks in the agent's terminal, then turn the hooks on and trust them. If you have already sent a message, start a new session after that. If adehq's hooks are not in the list, update Codex to 0.178 or later and restart the agent.",
    },
  },
  {
    name: "not_recognised",
    kind: "not_recognised",
    agent: {
      client: "codex",
      state: "unknown",
      notes: ["session_pending", "launch_shape", "hooks_pending"],
    },
    text: {
      ru: "adehq не видит, чем занят агент: не удалось узнать, какой Codex запущен. Установите Codex с официального сайта или через npm и перезапустите агента.",
      en: "adehq cannot see what the agent is doing: it could not tell which Codex is running. Install Codex from the official site or through npm and restart the agent.",
    },
  },
  {
    name: "reported_unmatched",
    kind: "reported_unmatched",
    agent: {
      state: "unknown",
      notes: ["session_unverified"],
      session: {
        ...terminals[0]!.agent!.session,
        verification: "unverified",
      },
    },
    text: {
      ru: "adehq не видит, чем занят агент: тот сообщает о другой сессии, а не о запущенной из adehq. Перезапустите агента с новой сессией.",
      en: "adehq cannot see what the agent is doing: the agent reports another session, not the one adehq started. Restart it with a new session.",
    },
  },
  {
    name: "silent",
    kind: "silent",
    agent: {},
    text: {
      ru: "adehq не видит, чем занят агент: сообщений от него пока нет. Проверьте его вкладку.",
      en: "adehq cannot see what the agent is doing: it has not reported yet. Check its tab.",
    },
  },
];

const problemTabs = () =>
  problems.map((problem, index) => tab(index, problem.agent));

for (const language of languages) {
  for (const width of widths) {
    test(`the header says what each hook problem costs, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      test.setTimeout(90_000);
      await page.clock.setFixedTime(now);
      const tabs = problemTabs();
      await open(page, tabs, { width, language });
      for (const [index, problem] of problems.entries()) {
        await page.goto(tabUrl(tabs[index]!));
        const line = lineOf(page);
        if (width === 390) {
          const warning = headerOf(page).locator(".role-warning");
          await expect(warning).toBeVisible();
          await expect(warning).toHaveText(problem.text[language]);
          await expect(line).toBeHidden();
          await warning.click();
          await expect(line).toBeVisible();
        }
        await expect(line).toHaveCount(1);
        await expect(line).toHaveAttribute("data-hook-status", problem.kind);
        await expect(line.getByRole("status")).toHaveText(
          problem.text[language],
        );
        // Only a missing approval is settled in Codex's own /hooks.
        if (problem.kind === "not_approved")
          await expect(line).toContainText("/hooks");
        else await expect(line).not.toContainText("/hooks");
        await expect(line.getByRole("link")).toHaveCount(0);
        await frame(page, info, `header-${problem.name}-${language}-${width}`);
        if (problem.kind !== "silent") continue;
        // The line names no cause; the possible ones wait behind a press.
        const causes = line.getByRole("listitem");
        await expect(causes).toHaveCount(0);
        await line
          .getByRole("button", {
            name: language === "ru" ? "Возможные причины" : "Possible causes",
          })
          .click();
        await expect(causes).toHaveCount(3);
        await frame(page, info, `header-silent-causes-${language}-${width}`);
      }
    });

    test(`both rosters mark each role with a hook problem, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      test.setTimeout(60_000);
      await page.clock.setFixedTime(now);
      const tabs = problemTabs();
      await open(page, tabs, { width, language });
      for (const [place, url, row] of [
        ["roster", rosterUrl, rosterRow],
        ["global", globalUrl, globalRow],
      ] as const) {
        await page.goto(url);
        for (const [index, problem] of problems.entries()) {
          const chip = row(page, tabs[index]!).locator("[data-hook-status]");
          await expect(chip).toHaveText(work[language]);
          await expect(chip).toHaveAttribute("data-hook-status", problem.kind);
          await expect(chip).toHaveAttribute("title", problem.text[language]);
          if (place !== "global") continue;
          // The state is whole: it takes a second line rather than being cut.
          const state = row(page, tabs[index]!).locator(".agent-row-state");
          expect(
            await state.evaluate(
              (cell) => cell.scrollWidth <= cell.clientWidth,
            ),
          ).toBe(true);
        }
        await frame(page, info, `${place}-every-${language}-${width}`);
      }
    });

    test(`a long role name keeps its chip whole, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      const item = tab(
        0,
        {},
        "Разработчик платёжного шлюза и сверки банковских выписок 12",
      );
      await open(page, [item], { width, language });
      for (const [place, url, row] of [
        ["roster", rosterUrl, rosterRow],
        ["global", globalUrl, globalRow],
      ] as const) {
        await page.goto(url);
        const chip = row(page, item).locator("[data-hook-status]");
        await expect(chip).toBeVisible();
        // Whole pixels: the chip is neither cut off nor outside its row.
        expect(
          await chip.evaluate((element) => {
            const chip = element.getBoundingClientRect();
            const row = element.closest(".agent-row")!.getBoundingClientRect();
            return (
              Math.floor(chip.left) >= Math.floor(row.left) &&
              Math.floor(chip.right) <= Math.ceil(row.right) &&
              element.scrollWidth <= element.clientWidth
            );
          }),
        ).toBe(true);
        await frame(page, info, `${place}-long-${language}-${width}`);
      }
      await page.goto(tabUrl(item));
      if (width === 390) {
        const warning = headerOf(page).locator(".role-warning");
        await expect(warning).toBeVisible();
        await expect(warning).toHaveText(
          problems.find((problem) => problem.kind === "silent")!.text[language],
        );
        await expect(lineOf(page)).toBeHidden();
        await warning.click();
      }
      await expect(lineOf(page)).toBeVisible();
      await frame(page, info, `header-long-${language}-${width}`);
    });

    test(`a session without a limit reading says so, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      const item = tab(0, {
        state: "running",
        notes: ["statusline_unavailable"],
        session: {
          ...terminals[0]!.agent!.session,
          verification: "verified",
        },
      });
      await open(page, [item], {
        width,
        language,
        limits: { [mainAccount]: reading({ used_percent: 62 }) },
      });
      await page.goto(tabUrl(item));
      const header = headerOf(page);
      const row = header.locator(".role-tab-limit-unknown");
      const limitMessage =
        language === "ru"
          ? "Лимит неизвестен: adehq не смог подключить к Claude Code свою строку состояния, а данные о лимите приходят через неё."
          : "The limit is unknown: adehq could not connect its status line to Claude Code, and limit readings come through it.";
      if (width === 390) {
        const warning = header.locator(".role-warning");
        await expect(warning).toBeVisible();
        await expect(warning).toHaveText(limitMessage);
        await expect(row).toBeHidden();
        await warning.click();
        await expect(row).toBeVisible();
      }
      await expect(row.locator("dt")).toHaveText(
        language === "ru" ? "Лимит" : "Limit",
      );
      await expect(row.locator("dd")).toHaveText(
        language === "ru" ? "неизвестен" : "unknown",
      );
      await expect(header.locator('[data-limit="unknown"]')).toHaveText(
        limitMessage,
      );
      await expect(header.locator(".role-tab-facts")).not.toContainText(
        /\d\s*%/,
      );
      await frame(page, info, `header-limit-${language}-${width}`);
    });
  }
}

/** The account's reading of an hour ago, before every launch here. */
function reading(
  window: Partial<
    NonNullable<NonNullable<ControlSetup["limits"]>[string]>["windows"][number]
  >,
): NonNullable<ControlSetup["limits"]>[string] {
  return {
    source: "claude_statusline",
    read_at: iso(now - 3_600_000),
    verdict: window.reached ? "full" : "room",
    windows: [
      {
        name: "five_hour",
        used_percent: 100,
        resets_at: iso(now + 3_600_000),
        window_minutes: 300,
        reached: false,
        ...window,
      },
    ],
  };
}

for (const [name, notes, window, shown] of [
  [
    "a reading is shown where the session sends one",
    [],
    { used_percent: 62 },
    /осталось 38\s*%/,
  ],
  [
    "a reached limit stands until the reset it names",
    ["statusline_unavailable"],
    { reached: true },
    /Достигнут/,
  ],
  [
    "an old reached limit without a reset is not current",
    ["statusline_unavailable"],
    { reached: true, resets_at: null },
    /неизвестен/,
  ],
] as const)
  test(name, async ({ page }) => {
    await page.clock.setFixedTime(now);
    const item = tab(0, {
      state: "running",
      notes: [...notes],
      session: { ...terminals[0]!.agent!.session, verification: "verified" },
    });
    await open(page, [item], { limits: { [mainAccount]: reading(window) } });
    await page.goto(tabUrl(item));
    const header = headerOf(page);
    await expect(header.locator(".role-tab-facts")).toContainText(shown);
    await expect(header.locator('[data-limit="unknown"]')).toHaveCount(
      String(shown).includes("неизвестен") ? 1 : 0,
    );
  });

test("a confirmed session stands only in the tooltip of the state", async ({
  page,
}) => {
  await page.clock.setFixedTime(now);
  const verified = (client: Agent["client"]): Partial<Agent> => ({
    client,
    state: "running",
    notes: [],
    session: {
      ...terminals[0]!.agent!.session,
      verification: "verified",
      bound_at: iso(now - 120_000),
    },
  });
  const quiet = [
    tab(0, verified("claude_code")),
    tab(1, verified("codex")),
    // Neither a first message still to come nor a short wait is a problem.
    tab(2, { client: "codex", state: "unknown", notes: ["session_pending"] }),
    tab(3, { client: "antigravity" }),
    tab(4, { state_since: iso(now - 10_000) }),
  ];
  await open(page, quiet);
  for (const [url, row] of [
    [rosterUrl, rosterRow],
    [globalUrl, globalRow],
  ] as const) {
    await page.goto(url);
    for (const item of quiet) {
      await expect(row(page, item)).toBeVisible();
      await expect(row(page, item).locator("[data-hook-status]")).toHaveCount(
        0,
      );
    }
  }
  for (const [index, item] of quiet.entries()) {
    await page.goto(tabUrl(item));
    const state = headerOf(page).locator(".role-tab-state");
    await expect(state).toBeVisible();
    await expect(lineOf(page)).toHaveCount(0);
    if (index < 2)
      await expect(state).toHaveAttribute(
        "title",
        "Сессия подтверждена в 09:58",
      );
    else await expect(state).not.toHaveAttribute("title");
    await expect(headerOf(page)).not.toContainText(/хук/i);
  }
});

for (const [place, url] of [
  ["header", null],
  ["roster", rosterUrl],
  ["global roster", globalUrl],
] as const)
  test(`the ${place} waits 30 s for the first report, from each launch's own start`, async ({
    page,
  }) => {
    // The page loads a minute before the launch: only the test moves its clock on.
    await page.clock.install({ time: now - 60_000 });
    const item = tab(0, { state_since: iso(now) });
    await open(page, [item]);
    await page.goto(url ?? tabUrl(item));
    const row = url === globalUrl ? globalRow : rosterRow;
    await expect(url ? row(page, item) : headerOf(page)).toBeVisible();
    // The project page's other view stays mounted, hidden, with its own mark.
    const status = url
      ? row(page, item).locator("[data-hook-status]")
      : lineOf(page);
    await page.clock.pauseAt(now + 29_000);
    await expect(status).toHaveCount(0);
    await page.clock.runFor(1_000);
    await expect(status).toHaveCount(1);

    const restarted: Common_Terminal = {
      ...item,
      generation: 2,
      agent: { ...item.agent!, state_since: iso(now + 30_000) },
    };
    await publishTerminal(page, restarted);
    await expect(status).toHaveCount(0);
    await page.clock.runFor(29_000);
    await expect(status).toHaveCount(0);
    await page.clock.runFor(1_000);
    await expect(status).toHaveCount(1);

    await publishTerminal(page, { ...restarted, state: "lost" });
    await expect(status).toHaveCount(0);
  });

for (const width of [390, 1440])
  test(`one message beside an unconfirmed launch at ${width}px`, async ({
    page,
  }, info) => {
    test.setTimeout(60_000);
    await page.clock.setFixedTime(now);
    const tabs = [
      tab(0),
      tab(1, { state: "unknown", notes: ["hooks_disabled"] }),
      tab(2, { state: "unknown", notes: ["unsupported_version"] }),
    ];
    await open(page, tabs, { width, launch: unverified });

    await page.goto(rosterUrl);
    for (const [index, item] of tabs.entries()) {
      const entry = page
        .locator(".roster-item")
        .filter({ has: rosterRow(page, item) });
      await expect(entry).toBeVisible();
      await expect(entry.locator("[data-hook-status]")).toHaveCount(
        index === 0 ? 0 : 1,
      );
      await expect(entry.locator('[data-launch="unverified"]')).toHaveCount(
        index === 0 ? 1 : 0,
      );
    }
    await frame(page, info, `roster-notice-ru-${width}`);

    // The roster of all projects has no such notice, so its chip says it.
    await page.goto(globalUrl);
    await expect(
      globalRow(page, tabs[0]!).locator("[data-hook-status]"),
    ).toHaveText("Работа не видна");

    for (const [index, item] of tabs.entries()) {
      await page.goto(tabUrl(item));
      const notice = headerOf(page).locator('[data-launch="unverified"]');
      if (width === 390) {
        if (index === 0) {
          await expect(
            headerOf(page).locator(
              '.role-summary > .role-tab-state[data-launch="unverified"]',
            ),
          ).toBeVisible();
          const detailNotice = headerOf(page).locator(
            '.role-details [data-launch="unverified"]',
          );
          await expect(detailNotice).toBeHidden();
          await headerOf(page)
            .locator(".role-details > .more-menu-toggle")
            .click();
          await expect(detailNotice).toBeVisible();
          await expect(lineOf(page)).toHaveCount(0);
        } else {
          const warning = headerOf(page).locator(".role-warning");
          await expect(warning).toBeVisible();
          await expect(lineOf(page)).toBeHidden();
          await warning.click();
          await expect(lineOf(page)).toBeVisible();
          await expect(notice).toHaveCount(0);
        }
      } else {
        // Whichever is expected first: its counterpart must then be absent.
        await expect(index === 0 ? notice : lineOf(page)).toBeVisible();
        await expect(index === 0 ? lineOf(page) : notice).toHaveCount(0);
      }
      await frame(
        page,
        info,
        `header-notice-${["silent", "off", "too_old"][index]}-ru-${width}`,
      );
    }
  });

test("the Dialogue's own Codex notice is not said twice in one view", async ({
  page,
}, info) => {
  await page.clock.setFixedTime(now);
  const item = tab(0, {
    client: "codex",
    state: "unknown",
    notes: ["session_pending", "hooks_pending"],
  });
  await open(page, [item], {
    dialogueRead: {
      state: "unavailable",
      client: "codex",
      reason: "session_pending",
      codex_setup: {
        hooks_path: "/accounts/codex/hooks.json",
        state: "approval_needed",
        launch_shape: false,
      },
    },
  });
  // Wide: the Dialogue stands beside the terminal with its notice.
  await page.goto(tabUrl(item));
  const notice = page.locator(".dialogue-notice");
  await expect(notice).toBeVisible();
  await expect(lineOf(page)).toHaveCount(0);
  await frame(page, info, "header-dialogue-notice-ru-1440");

  // Narrow: the terminal alone has no notice, so the header says it.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(notice).toBeHidden();
  const warning = headerOf(page).locator(".role-warning");
  await expect(warning).toBeVisible();
  await expect(lineOf(page)).toBeHidden();
  await warning.click();
  await expect(lineOf(page)).toBeVisible();
  await expect(lineOf(page)).toHaveAttribute(
    "data-hook-status",
    "not_approved",
  );
  await headerOf(page).locator(".role-details > .more-menu-toggle").click();
  await page
    .getByRole("group", { name: "Что показать у роли" })
    .getByRole("button", { name: "Диалог" })
    .click();
  await expect(notice).toBeVisible();
  await expect(warning).toHaveCount(0);
  await expect(lineOf(page)).toHaveCount(0);
});
