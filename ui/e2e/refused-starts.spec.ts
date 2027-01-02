// ADE-1138: draw the refused agent starts offered by the core in both languages.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type {
  Common_AdapterRole,
  Common_RefusedStart,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  ahead,
  leadRole,
  mainAccount,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { repeatEnterOn } from "./support/held-enter";
import { addLateAnswers, answerWith, sentTimes } from "./support/late-answer";
import { nothingWaits } from "./support/waiting-core";

const account =
  "ContinentalClaudeSubscriptionAccountForSharedEngineeringAndReleaseCoordination";
const refusalId = "01a254bc-f780-7006-8006-5eed00001138";
const worker = terminals.find((terminal) => terminal.id === workerTerminal)!;
const terminalUrl = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;

const labels = {
  ru: {
    lead: "Лид",
    worker: "Разработчик 2",
    newRole: "Редактор",
    start: "Запустить",
    gotIt: "Понятно",
    open: "Открыть агента",
    refused: "Отклонённые запуски",
    stopped: "«Лид» просит запустить этого агента",
    running: "«Лид» просит перезапустить этого агента",
    prospective: "Этот агент просит запустить «Редактор»",
    reset: `, но лимит аккаунта «${account}» кончился. Сбросится `,
    keepsWorking: " Пока работает прежний.",
    undated: `«Лид» просит запустить этого агента, но лимит аккаунта «${account}» кончился, когда сбросится, неизвестно. Можно запустить самому.`,
    ready: "Лимит сбросился, агента можно запустить.",
    readyNewRole: "Лимит сбросился, можно запустить «Редактор».",
  },
  en: {
    lead: "Lead",
    worker: "Developer 2",
    newRole: "Editor",
    start: "Start",
    gotIt: "Got it",
    open: "Open the agent",
    refused: "Refused starts",
    stopped: '"Lead" asked to start this agent',
    running: '"Lead" asked to restart this agent',
    prospective: 'This agent asked to start "Editor"',
    reset: `, but the account "${account}" has reached its limit. It resets `,
    keepsWorking: " The current one keeps working.",
    undated: `"Lead" asked to start this agent, but the account "${account}" has reached its limit, and the reset time is unknown. You can start it yourself.`,
    ready: "The limit has reset, you can start the agent.",
    readyNewRole: 'The limit has reset, you can start "Editor".',
  },
};

type Language = keyof typeof labels;
type Width = 390 | 1440;

function refusedStart(language: Language): Common_RefusedStart {
  return {
    refusal_id: refusalId,
    asker: { role_id: leadRole, title: labels[language].lead },
    action: "start",
    reason: "vendor_limit_reached",
    account_id: mainAccount,
    account_label: account,
    generation: worker.generation,
    at: ago(3),
    resets_at: ahead(60),
    can_start: false,
    needs_person: false,
  };
}

function tab(
  text: (typeof labels)[Language],
  line: Common_RefusedStart,
  stopped: boolean,
): Common_Terminal {
  return {
    ...worker,
    title: text.worker,
    title_user: text.worker,
    state: stopped ? "exited" : "running",
    exit: stopped
      ? {
          reason: "closed",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at: ago(5),
        }
      : null,
    agent: {
      ...worker.agent!,
      state: stopped ? "ended" : "running",
      state_since: ago(5),
      session: {
        ...worker.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
    refused_starts: [line],
  };
}

async function open(
  page: Page,
  language: Language,
  width: Width,
  terminal: Common_Terminal,
  url = terminalUrl,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [terminal];
  await addControlCore(page, {
    ...setup,
    available: true,
    refusedStarts: true,
    sessions: [],
    consents: [],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            title: terminal.title,
            state: terminal.agent!.state,
            control: {
              ...role.control!,
              launch: {
                generation: terminal.generation,
                state: terminal.state === "exited" ? "exited" : "brief_running",
                spawned_at: ago(15),
                at: ago(5),
              },
            },
          }
        : role,
    ),
  });
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  expect(await page.evaluate(() => window.innerWidth)).toBe(width);
  await expectColumns(page);
}

const refusalRow = (page: Page) =>
  page.locator(`.project-terminals [data-refusal="${refusalId}"]`);

function withReset(beforeTime: string, afterTime = "") {
  const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // The core supplies the instant, and the window draws it in its local clock.
  return new RegExp(
    `^${escape(beforeTime)}.*\\d{1,2}:\\d{2}[^.]*\\.${escape(afterTime)}$`,
  );
}

async function atReset(page: Page, line: Common_RefusedStart) {
  await page.clock.setFixedTime(new Date(Date.parse(line.resets_at!) + 1000));
}

async function frame(
  page: Page,
  info: TestInfo,
  row: Locator,
  message: Locator,
  width: Width,
  name: string | undefined,
  scroll = true,
) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  if (scroll) await row.scrollIntoViewIfNeeded();
  await expect(row).toBeInViewport({ ratio: 1 });
  const windowSize = await page.evaluate(() => ({
    width: window.innerWidth,
    overflow:
      document.documentElement.scrollWidth -
      document.documentElement.clientWidth,
  }));
  expect(windowSize.width).toBe(width);
  expect(windowSize.overflow, "the page scrolls sideways").toBeLessThanOrEqual(
    0,
  );
  for (const [part, label] of [
    [row, "refusal row"],
    [message, "refusal text"],
  ] as const) {
    const overflow = await part.evaluate(
      (element) => element.scrollWidth - element.clientWidth,
    );
    expect(overflow, `${label} scrolls sideways`).toBeLessThanOrEqual(0);
  }
  if (name)
    await shot(page, {
      path: info.outputPath(`ade-1138-${name}.png`),
      animations: "disabled",
    });
}

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440] as const) {
    const text = labels[language];
    const label = `${language}-${width}`;
    const visual = { tag: "@webkit" };

    test(
      `a stopped agent keeps its refusal after reset, ${label}`,
      visual,
      async ({ page }, info) => {
        const line = refusedStart(language);
        const terminal = tab(text, line, true);
        await open(page, language, width, terminal);
        const row = refusalRow(page);
        const message = row.getByRole("status");
        await expect(
          page.locator(".project-terminals .stopped-role"),
        ).toBeVisible();
        await expect(message).toHaveText(withReset(text.stopped + text.reset));
        await expect(
          row.getByRole("button", { name: text.gotIt, exact: true }),
        ).toBeEnabled();
        await frame(page, info, row, message, width, `stopped-${label}`);

        await atReset(page, line);
        await publishTerminal(page, {
          ...terminal,
          refused_starts: [{ ...line, can_start: true }],
        });
        await expect(message).toHaveText(text.ready);
        await frame(
          page,
          info,
          row,
          message,
          width,
          `stopped-after-reset-${label}`,
        );
      },
    );

    test(
      `a refused restart leaves the current agent running, ${label}`,
      visual,
      async ({ page }, info) => {
        const line = { ...refusedStart(language), action: "relaunch" } as const;
        const terminal = tab(text, line, false);
        await open(page, language, width, terminal);
        const row = refusalRow(page);
        const message = row.getByRole("status");
        await expect(message).toHaveText(
          withReset(text.running + text.reset, text.keepsWorking),
        );
        await expect(
          page.locator(".project-terminals .stopped-role"),
        ).toHaveCount(0);
        await frame(page, info, row, message, width, `running-${label}`);

        await atReset(page, line);
        await publishTerminal(page, { ...terminal, refused_starts: [] });
        await expect(row).toHaveCount(0);
        await expect(
          page.locator('.terminal-tab[aria-selected="true"]'),
        ).toHaveAttribute("data-terminal", terminal.id);
      },
    );

    test(
      `the asker's refusal names the new role before and after reset, ${label}`,
      visual,
      async ({ page }, info) => {
        const line: Common_RefusedStart = {
          ...refusedStart(language),
          asker: { role_id: workerRole, title: text.worker },
          generation: null,
          new_role: { key: "editor", title: text.newRole },
        };
        const terminal = tab(text, line, false);
        await open(page, language, width, terminal);
        const row = refusalRow(page);
        const message = row.getByRole("status");
        await expect(message).toHaveText(
          withReset(text.prospective + text.reset),
        );
        await expect(
          row.getByRole("button", { name: text.start, exact: true }),
        ).toBeEnabled();
        await frame(page, info, row, message, width, `new-role-${label}`);

        await atReset(page, line);
        await publishTerminal(page, {
          ...terminal,
          refused_starts: [{ ...line, can_start: true }],
        });
        await expect(message).toHaveText(text.readyNewRole);
        await frame(
          page,
          info,
          row,
          message,
          width,
          `new-role-after-reset-${label}`,
        );
      },
    );

    test(
      `Waiting for you shows the undated refusal, ${label}`,
      visual,
      async ({ page }, info) => {
        const line: Common_RefusedStart = {
          ...refusedStart(language),
          resets_at: null,
          needs_person: true,
        };
        await open(
          page,
          language,
          width,
          tab(text, line, true),
          "/?section=overview",
        );
        const section = page.locator('.waiting-page [data-kind="refused"]');
        await expect(section.locator("h3 > span").first()).toHaveText(
          text.refused,
        );
        const row = section.locator(`[data-waiting="${refusalId}"]`);
        const message = row.locator(".waiting-title");
        await expect(message).toHaveText(text.undated);
        await expect(row.locator(".waiting-where")).toContainText(text.open);
        await frame(page, info, row, message, width, `waiting-${label}`);

        await row.getByRole("button").click();
        await expect(refusalRow(page).getByRole("status")).toHaveText(
          text.undated,
        );
      },
    );
  }

for (const width of [390, 1440] as const)
  test(
    `refusal notices leave one Start in the stopped card and one for a new role, RU ${width}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "The shared notice and both placements of Start must fit the narrow tab and the desktop tab beside its columns.",
      },
    },
    async ({ page, context }, info) => {
      const text = labels.ru;
      const line = refusedStart("ru");
      const startButton = { name: text.start, exact: true };
      await addLateAnswers(page);
      await open(page, "ru", width, tab(text, line, true));
      const row = refusalRow(page);
      const message = row.locator("p[role=status]");
      const terminal = page.locator(".project-terminals");
      const start = terminal.getByRole("button", startButton);
      await expect(start).toHaveCount(1);
      await expect(row.getByRole("button", startButton)).toBeEnabled();
      const stoppedCard = terminal.locator(".stopped-role");
      await expect(stoppedCard.getByRole("button", startButton)).toHaveCount(0);
      await expect(
        stoppedCard.getByRole("button", {
          name: "Показать вывод",
          exact: true,
        }),
      ).toBeVisible();
      await expect(row).toHaveClass("role-tab-limit");
      await expect(message).toHaveText(withReset(text.stopped + text.reset));
      await frame(
        page,
        info,
        row,
        message,
        width,
        `notice-stopped-ru-${width}`,
        false,
      );
      await expect(start).toBeInViewport({ ratio: 1 });

      await repeatEnterOn(page, start);
      expect(await sentTimes(page, "agent.relaunch")).toBe(0);
      await start.click();
      await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(1);

      const asker = await context.newPage();
      const prospective: Common_RefusedStart = {
        ...line,
        asker: { role_id: workerRole, title: text.worker },
        generation: null,
        new_role: { key: "editor", title: text.newRole },
      };
      await open(asker, "ru", width, tab(text, prospective, false));
      const newRole = refusalRow(asker);
      const newMessage = newRole.locator("p[role=status]");
      await expect(newRole).toHaveClass("role-tab-limit");
      await expect(newMessage).toHaveText(
        withReset(text.prospective + text.reset),
      );
      await expect(newRole.getByRole("button", startButton)).toBeEnabled();
      await frame(
        asker,
        info,
        newRole,
        newMessage,
        width,
        width === 390 ? "notice-new-role-ru-390" : undefined,
      );
    },
  );

test(
  "ADE1138 R1 B4 the waiting role uses its one guarded Start from both rosters",
  { tag: "@webkit" },
  async ({ page }) => {
    const text = labels.ru;
    const billing = ru.core.launchAccount.fullLimit;
    const payer = { ...accounts[0]!, overage: "possible" as const };
    const line = {
      ...refusedStart("ru"),
      account_id: payer.id,
      account_label: payer.label,
      generation: null,
    };
    const seed = roles[0]!;
    const pm: Common_AdapterRole = {
      ...seed,
      key: "pm",
      title: "PM",
      state: "never_started",
      terminal_id: null,
      control: { ...seed.control!, set: "pm" },
      refused_starts: [line],
    };
    const readAt = ago(1);
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [payer],
      roles: [pm, roles[1]!],
      terminals: [terminals[0]!],
      refusedStarts: true,
      launches: ["started"],
      fullLimit: { account: payer.id, readAt, mayChargeExtra: true },
      planPreviews: {
        [pm.id]: {
          active: null,
          next: null,
          outcome: null,
          retry_at: null,
          reason: "vendor_limit_reached",
          limits: [],
          auto_move: false,
          skipped: [],
          choice: {
            account_id: payer.id,
            client: "claude_code",
            applies: true,
            reason: "vendor_limit_reached",
            retry_at: null,
          },
        },
      },
    });
    await page.goto("/?section=agents");
    const actions = { name: /^Запустить(?:\s|$)/ };
    const global = page
      .locator(".global-roster")
      .locator(`[data-refusal="${refusalId}"]`);
    await expect(
      global.getByRole("button", { name: text.gotIt, exact: true }),
    ).toBeVisible();
    await expect(global.getByRole("button", actions)).toHaveCount(0);

    await page.goto(`/?project=${teamId}&tab=agents`);
    const notice = page.locator(`[data-refusal="${refusalId}"]`);
    const row = page.locator(".roster-item").filter({ has: notice });
    const start = row.getByRole("button", actions);
    await expect(start).toHaveCount(1);
    await expect(notice.getByRole("button", actions)).toHaveCount(0);
    await expect(
      notice.getByRole("button", { name: text.gotIt, exact: true }),
    ).toBeVisible();
    await start.click();

    const dialog = page.getByRole("dialog", {
      name: billing.full(payer.label),
    });
    await expect(dialog.getByText(billing.startQuestion)).toBeVisible();
    await expect(
      dialog.getByRole("button", { name: billing.cancel, exact: true }),
    ).toBeFocused();
    const starts = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.start")
        .map(({ args }) => args);
    expect(await starts()).toMatchObject([
      {
        role: { key: pm.key, title: pm.title },
        account_id: payer.id,
      },
    ]);
    expect((await starts())[0]).not.toHaveProperty("confirm_full_limit");
    await dialog
      .getByRole("button", { name: billing.start, exact: true })
      .click();
    await expect.poll(starts).toMatchObject([
      { role: { key: pm.key }, account_id: payer.id },
      {
        role: { key: pm.key },
        account_id: payer.id,
        expect_account_id: payer.id,
        confirm_full_limit: { read_at: readAt },
      },
    ]);
  },
);

test(
  "ADE1138 R1 intent a managed refusal can retry without downgrading to the terminal",
  { tag: "@chromium" },
  async ({ page }) => {
    const text = labels.ru;
    const composer = ru.terminal.dialogue.composer;
    const line = {
      ...refusedStart("ru"),
      asker: { role_id: workerRole, title: text.worker },
      generation: null,
      new_role: { key: "editor", title: text.newRole },
    };
    const start = {
      refusal_id: line.refusal_id,
      project_id: teamId,
      role: line.new_role,
      client: "claude_code",
      account_id: mainAccount,
      cwd: { kind: "project" },
      control: { set: "worker" },
      prompt: "Review the release notes.",
      sandbox: "worktree",
      managed: true,
    };
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [tab(text, line, false)],
      refusedStarts: true,
      launches: ["package_unavailable", "package_unavailable"],
    });
    await page.goto(terminalUrl);
    await answerWith(page, "agent.refused_start.get", { start });
    await refusalRow(page)
      .getByRole("button", { name: text.start, exact: true })
      .click();

    const managed = page.locator(".managed-notice[role=alert]");
    const retry = managed.getByRole("button", {
      name: composer.prepareAgain,
      exact: true,
    });
    await expect(retry).toBeVisible();
    await expect(
      managed.getByRole("button", {
        name: composer.runInTerminal,
        exact: true,
      }),
    ).toHaveCount(0);
    await retry.click();

    await expect
      .poll(async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "agent.start")
          .map(({ args }) => args),
      )
      .toEqual([start, start]);
  },
);
