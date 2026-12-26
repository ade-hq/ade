import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { ru } from "../src/i18n/ru";
import type {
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
  controlRequests,
  heldRelaunches,
  mainAccount,
  nightAccount,
  planQuestions,
  publishTerminal,
  roles,
  teamId,
  terminals,
  type ControlSetup,
} from "./support/control-core";

const rosterUrl = `/?project=${teamId}&tab=agents`;
const longName =
  "Разработчик платёжного шлюза и сопровождения международных переводов";
const accountName = accounts.find(
  (account) => account.id === mainAccount,
)!.label;
const startText = ru.team.roster.live;
const recoveryText = ru.control.recovery;
const id = (number: number) =>
  `01a254bc-f780-7887-8887-${String(number).padStart(12, "0")}`;
const removal = readFileSync(".github/ade-887-removal", "utf8").trim();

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
  > & { localRole?: string; standalone?: Common_Terminal } = {},
  tab = "agents",
) {
  await page.addInitScript((activeRemoval) => {
    localStorage.setItem("ade.ui.language.v1", "ru");
    sessionStorage.setItem("ade.887.removal", activeRemoval);
  }, removal);
  const { localRole, standalone, ...coreSetup } = setup;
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
      ...(agent.role_id === localRole
        ? { local: { address: "http://localhost:11434/v1", model: "work" } }
        : {}),
      control: {
        ...roles[1]!.control!,
        set: terminal === pm ? ("pm" as const) : ("worker" as const),
        launch: null,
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
    tab === "agents" ? rosterUrl : `/?project=${teamId}&tab=${tab}`,
  );
  if (removal === "automatic-name")
    await page.addStyleTag({
      content:
        ".roster-table[data-live]:has(.roster-start) .agent-row[data-stopped]:not([data-roster-start]) .agent-row-name-text { white-space: nowrap; }",
    });
  if (removal === "mixed-name-room")
    await page.addStyleTag({
      content: [
        ".roster-table[data-live][data-standalone]:has(.roster-start) :is(.roster-columns, .agent-row) {",
        "grid-template-columns: 2rem minmax(6rem, 1.4fr) minmax(9rem, 1.15fr) minmax(7.25rem, 0.6fr)",
        "minmax(8.25rem, 0.9fr) minmax(3.5rem, 0.7fr) 9rem;",
        "}",
      ].join("\n"),
    });
  if (removal === "mixed-grid")
    await page.addStyleTag({
      content: `
        .roster-table[data-live][data-standalone] .roster-item:has(> .roster-start) {
          grid-template-columns: minmax(0, 1fr) max-content;
        }
        .roster-table[data-live][data-standalone] :is(.roster-start, .roster-start > .role-tab-action) {
          display: contents;
        }
        .roster-table[data-live][data-standalone] .roster-start button {
          grid-column: 2;
          grid-row: 1;
          justify-self: end;
          margin-inline-end: var(--space-3);
        }
      `,
    });
  if (removal === "button-column" || removal === "wide-stack") {
    const narrow = removal === "button-column";
    await page.addStyleTag({
      content: `
        .roster-table[data-live] .roster-item:has(> .roster-start) {
          grid-template-columns: ${narrow ? "minmax(0, 1fr) 1.25rem" : "minmax(0, 1fr)"} !important;
        }
        .roster-table[data-live] .roster-item > .roster-start {
          display: block;
          grid-column: ${narrow ? "2" : "1"};
          grid-row: ${narrow ? "1" : "auto"};
          overflow: hidden;
          padding-inline: 0;
        }
        .roster-start > .role-tab-action { display: grid; }
        .roster-start button { grid-column: auto; grid-row: auto; justify-self: start; }
      `,
    });
  }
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
  "a stopped agent starts from its roster row and the page stays on Agents",
  {
    tag: ["@chromium", "@nightly-webkit"],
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

test(
  "a refused start stays under its own row when another agent's row changes",
  {
    tag: ["@chromium", "@nightly-webkit"],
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
  { tag: ["@chromium", "@nightly-webkit"] },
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
  { tag: ["@chromium", "@nightly-webkit"] },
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
  { tag: ["@chromium", "@nightly-webkit"] },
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
    tag: ["@chromium", "@nightly-webkit"],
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
    tag: ["@chromium", "@nightly-webkit"],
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
  { tag: ["@chromium", "@nightly-webkit"] },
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
    tag: ["@chromium", "@nightly-webkit"],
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
    await projectTab(page, "Обзор").click();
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

async function expectWholeRowWords(shown: Locator) {
  await expect(shown).toBeVisible();
  const faults = await shown.evaluate((element) => {
    const clipping = new Map<Element, boolean>();
    for (let box: Element | null = element; box; box = box.parentElement) {
      const { overflowX, overflowY } = getComputedStyle(box);
      clipping.set(box, overflowX !== "visible" || overflowY !== "visible");
      if (box.matches(".roster-item")) break;
    }
    const row = element.closest(".roster-item")!.getBoundingClientRect();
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
  });
  expect(faults, "the name, state and Start remain whole in the row").toEqual(
    [],
  );
}

const extraWidth = removal === "capture-widths";
for (const [width, height] of extraWidth
  ? ([
      [960, 900],
      [1200, 900],
      [1440, 900],
    ] as const)
  : ([
      [390, 844],
      [800, 600],
      [1440, 900],
    ] as const))
  test(
    `the stopped row keeps its long name, stop reason and Start whole at ${width}px`,
    {
      tag: extraWidth ? [] : "@webkit",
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
        accounts: signedOutAccounts(nightAccount),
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
      const automaticFrame = async (file: string) => {
        await frame(file, row(page, automatic));
        const name = await row(page, automatic)
          .locator(".agent-row-name-text")
          .evaluate((name) => {
            const { overflowX, textOverflow, whiteSpace } =
              getComputedStyle(name);
            const row = name.closest(".agent-row")!;
            const neighbor = row
              .closest(".roster-item")
              ?.previousElementSibling?.querySelector(".agent-row");
            const ownLayout = getComputedStyle(row).display;
            const neighborLayout = neighbor
              ? getComputedStyle(neighbor).display
              : undefined;
            return {
              overflowX,
              textOverflow,
              whiteSpace,
              client: name.clientWidth,
              scroll: name.scrollWidth,
              ownLayout,
              neighborLayout,
              rowHeight: row.getBoundingClientRect().height,
              neighborHeight: neighbor?.getBoundingClientRect().height,
            };
          });
        console.log(
          `Automatic-return name at ${width}: ${JSON.stringify(name)}`,
        );
      };
      if (removal === "capture-main") {
        await expect(start(page, automatic)).toHaveCount(0);
        await automaticFrame("main-automatic-return");
        return;
      }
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
      if (removal === "wide-stack") await frame("wide-stack", row(page, long));
      expect(
        sharesLine,
        "only the wide layout places Start alongside the opener",
      ).toBe(width >= 1024);
      if (width === 1440) {
        if (removal === "table-divider")
          await page.addStyleTag({
            content: `
              .roster-table[data-live]:not([data-standalone]):has(.roster-start)
                .roster-columns {
                margin-inline-end: calc(var(--roster-start-column) + var(--space-2));
                padding-inline-end: var(--space-3);
              }
            `,
          });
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
      if (extraWidth) {
        const layout = await row(page, long).evaluate((item) => {
          const grid = getComputedStyle(item).gridTemplateColumns;
          const columns = item
            .closest(".roster-table")!
            .querySelector(".roster-columns")!;
          const headings = getComputedStyle(columns).display;
          const rosterWidth = item
            .closest(".roster-table")!
            .getBoundingClientRect().width;
          const table = item.closest(".roster-table")!;
          const bounds = [
            document.documentElement,
            table.closest(".pane")!,
            table,
          ].map((element) => {
            const { overflowX } = getComputedStyle(element);
            return {
              overflowX,
              client: element.clientWidth,
              scroll: element.scrollWidth,
            };
          });
          return { grid, headings, rosterWidth, bounds };
        });
        console.log(`Window ${width}, roster layout ${JSON.stringify(layout)}`);
        for (const box of layout.bounds)
          expect(
            box.scroll,
            "the page and roster fit without horizontal scrolling",
          ).toBeLessThanOrEqual(box.client + 1);
        await expectWholeRowWords(
          row(page, long).locator(".roster-start .role-action-reason"),
        );
        return;
      }
      await start(page, failed).scrollIntoViewIfNeeded();
      await expectWholeRowWords(
        state(page, failed).locator(":scope > span:last-child"),
      );
      await frame("failed-try", row(page, failed));
      await expect(state(page, signedOut)).toContainText("входа в аккаунт");
      await frame("sign-in-lost", row(page, signedOut));
      await expect(start(page, automatic)).toHaveCount(0);
      await automaticFrame("automatic-return");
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

const mixedCapture = removal === "mixed-capture";
for (const width of mixedCapture ? [960, 1200, 1440] : [1024, 1200, 1440]) {
  test(
    `a hand-started agent leaves room for the stopped row and Start at ${width}px`,
    {
      tag: mixedCapture ? [] : "@webkit",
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
      if (width === 960)
        expect(layout, "Start fits beneath the mixed card").toMatchObject({
          below: true,
          adoptionFits: true,
        });
      else if (width === 1440)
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
      if (removal === "mixed-name-room" || mixedCapture) {
        await item.scrollIntoViewIfNeeded();
        await shot(page, {
          path: info.outputPath(`ade-887-ru-mixed-${width}-${removal}.png`),
          animations: "disabled",
        });
        const reading = await item.evaluate((item) => {
          const name = item.querySelector(".agent-row-name-text")!;
          const row = item.querySelector(".agent-row")!;
          const table = item.closest(".roster-table")!;
          const pane = table.closest(".pane")!;
          const viewport = document.documentElement;
          const nameStyle = getComputedStyle(name);
          const columns = getComputedStyle(row).gridTemplateColumns;
          const bounds = [viewport, pane, table].map((element) => {
            const { overflowX } = getComputedStyle(element);
            return {
              overflowX,
              client: element.clientWidth,
              scroll: element.scrollWidth,
            };
          });
          const word = "международных";
          const walker = document.createTreeWalker(name, NodeFilter.SHOW_TEXT);
          let node = walker.nextNode();
          while (node && !node.textContent?.includes(word))
            node = walker.nextNode();
          const offset = node!.textContent!.indexOf(word);
          const range = new Range();
          range.setStart(node!, offset);
          range.setEnd(node!, offset + word.length);
          return {
            columns,
            nameWidth: name.getBoundingClientRect().width,
            wrap: nameStyle.overflowWrap,
            ranges: Array.from(range.getClientRects(), ({ x, y, width }) => ({
              x,
              y,
              width,
            })),
            bounds,
          };
        });
        console.log(`Mixed roster at ${width}: ${JSON.stringify(reading)}`);
        if (mixedCapture) {
          for (const box of reading.bounds)
            expect(
              box.scroll,
              "the page and roster fit without horizontal scrolling",
            ).toBeLessThanOrEqual(box.client + 1);
          await expectWholeRowWords(
            item.locator(".roster-start .role-action-reason"),
          );
        }
      }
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
  async ({ page }) => {
    const tab = stopped(1, "Разработчик");
    const accountWords = ru.core.launchAccount;
    const hint = "Нажмите, чтобы начать по плану или сменить аккаунт.";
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
