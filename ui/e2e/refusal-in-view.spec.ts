// ADE-515: the answer to a press comes into view by itself on a phone, by the
// way of ADE-489. After the press no case scrolls: a form's button is pressed
// where a person's scrolling stops, at the lower edge, or the form is sent
// from a field above it. The core is the bridge of `control-core.ts`: no real
// core, client or account.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  agentRole,
  ago,
  ahead,
  consents,
  controlRequests,
  mainAccount,
  nightAccount,
  roles,
  singleId,
  teamId,
  terminals,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  releaseAnswers,
} from "./support/late-answer";

test.use({ locale: "ru-RU", viewport: { width: 390, height: 844 } });

const text = {
  add: "Добавить роль",
  name: "Название роли",
  role: "Верстальщик",
  managed: /Писать в диалоге/,
  start: "Запустить",
  startAgent: "Запустить агента",
  startClaude: "Запустить Claude Code",
  adopt: "Сделать ролью",
  adoptGo: "Продолжить в роли",
  again: "Повторить",
  past: "Продолжить сессию",
  resume: "Продолжить",
  noPackage: "adehq не удалось загрузить или проверить свою копию Claude Code.",
  unsupported: "Ядро пока не умеет это делать",
  internal: "Внутренняя ошибка ядра",
  held: /^Аккаунт на паузе до .*\d.*\. Снимите паузу или выберите другой аккаунт\.$/,
};
const session = "0898aad5-7913-4fc5-b400-808fd31bff1b";
const held = { held: ahead(60 * 20), account: nightAccount };
const worker = terminals.find((item) => item.id === workerTerminal)!;
const workerRole = roles.find((role) => role.id === worker.agent!.role_id)!;
/** The worker as the core has it once its tab ended: the launch ended with it. */
const endedRole: Common_AdapterRole = {
  ...workerRole,
  control: {
    ...workerRole.control!,
    launch: {
      generation: worker.generation,
      state: "exited",
      spawned_at: ago(20),
      at: ago(3),
    },
  },
};
const endedRoles = roles.map((role) =>
  role.id === endedRole.id ? endedRole : role,
);

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
}

async function openWithDefault(
  page: Page,
  path: string,
  setup: Partial<ControlSetup>,
) {
  await addLateAnswers(page, "account.resolve");
  await open(page, path, setup);
  const account = accounts.find(({ id }) => id === mainAccount)!;
  await answerWith(page, "account.resolve", {
    account,
    binding: {
      client: account.client,
      account_id: account.id,
      resolved_by: "client_default",
    },
  });
  await releaseAnswers(page);
}

async function waitForDefault(form: Locator) {
  await expect(
    form.getByRole("combobox", { name: "Аккаунт", exact: true }),
  ).toContainText("По порядку запуска: «Claude, основной»");
}

const launches = async (page: Page) =>
  (await controlRequests(page)).filter(
    ({ op }) => op === "agent.start" || op === "agent.relaunch",
  );

/**
 * Presses the button where it has just come up over the phone's lower edge.
 * The page itself presses it: Playwright's click may scroll once more.
 */
async function pressAtEdge(button: Locator) {
  await expect(button).toBeEnabled();
  await expect(button).not.toHaveAttribute("aria-disabled", "true");
  const below = await button.evaluate((element: HTMLElement) => {
    element.scrollIntoView({ block: "end", behavior: "instant" });
    const room = innerHeight - element.getBoundingClientRect().bottom;
    element.click();
    return room;
  });
  // Else the answer would have room under the button anyway.
  expect(below).toBeLessThan(24);
}

/** The start was asked for and refused: what sent it is there to press again. */
async function refused(page: Page, button: Locator, times = 1) {
  await expect.poll(async () => (await launches(page)).length).toBe(times);
  await expect(button).toBeEnabled();
}

/** Drawn, in these words, and then whole on the screen: a red case says which. */
async function inView(refusal: Locator, words: string | RegExp) {
  await expect(refusal).toHaveCount(1);
  await expect(refusal.locator("p").first()).toHaveText(words);
  await expect(refusal).toBeInViewport({ ratio: 1 });
}

/** Nothing stands between what was pressed and its answer but a gap. */
async function rightUnder(pressed: Locator, refusal: Locator) {
  const [above, below] = await Promise.all(
    [pressed, refusal].map(async (part) => (await part.boundingBox())!),
  );
  const gap = below!.y - (above!.y + above!.height);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThanOrEqual(24);
}

async function frame(page: Page, info: TestInfo, name: string) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(390);
  await shot(page, {
    path: info.outputPath(`ade-515-${name}-ru-390.png`),
    animations: "disabled",
  });
}

test("the refused package comes into view under the role form", async ({
  page,
}, info) => {
  await openWithDefault(page, `/?project=${teamId}&tab=agents`, {
    launches: ["package_unavailable", "package_unavailable"],
  });
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  await panel.getByRole("button", { name: text.add, exact: true }).click();
  const form = panel.getByRole("form", { name: text.add });
  await form.getByRole("switch", { name: text.managed }).click();
  const name = form.getByRole("textbox", { name: text.name });
  await name.fill(text.role);
  await waitForDefault(form);
  const start = form.getByRole("button", { name: text.start, exact: true });
  await expect(start).not.toBeInViewport();
  await name.press("Enter");
  await refused(page, start);
  const refusal = panel.getByRole("alert");
  await inView(refusal, text.noPackage);
  // What the person typed and where they typed it stay.
  await expect(name).toBeFocused();
  await expect(name).toHaveValue(text.role);
  await frame(page, info, "package-role-form");
  // «Повторить» asks once more, and its answer comes into view too.
  await pressAtEdge(refusal.getByRole("button", { name: text.again }));
  await refused(page, start, 2);
  await inView(refusal, text.noPackage);
});

test("the general list brings the refusal of a role form into view", async ({
  page,
}, info) => {
  const plain: Common_Terminal = {
    ...worker,
    id: "01a254bc-f780-7002-8002-5eed00000515",
    generation: 3,
    position: 1,
    agent: undefined,
    accounts: undefined,
    shell: { program: "/bin/bash", args: [] },
    title: "Claude Code",
    title_user: null,
    title_program: "Claude Code",
    hand_session: { client: "claude_code", account_id: mainAccount },
  };
  const tabs = [...terminals, plain];
  await addLateAnswers(page);
  await open(page, "/?section=agents", { terminals: tabs, launches: [held] });
  const adopt = page
    .locator(".global-roster-standalone")
    .getByRole("button", { name: text.adopt, exact: true });
  await expect(adopt).toBeEnabled();
  await answerWith(page, "terminal.list", {
    terminals: tabs,
    adoption: {
      account_id: mainAccount,
      client: "claude_code",
      session_id: session,
    },
  });
  await adopt.click();
  const form = page.getByRole("form", { name: text.adopt });
  const name = form.getByRole("textbox", { name: text.name });
  await name.fill(text.role);
  await form.getByRole("checkbox").check();
  const go = form.getByRole("button", { name: text.adoptGo, exact: true });
  await pressAtEdge(go);
  await refused(page, go);
  await inView(page.getByRole("alert"), text.held);
  await expect(name).toHaveValue(text.role);
  await expect(form.getByRole("checkbox")).toBeChecked();
  await frame(page, info, "general-list-role-form");
});

test("the general list brings the refused package of a new agent into view", async ({
  page,
}) => {
  await openWithDefault(page, "/?section=agents", {
    terminals: [worker],
    roles: roles.filter((item) => item.id !== agentRole),
    launches: ["package_unavailable"],
  });
  const project = page.locator(".global-roster-teamless li").filter({
    has: page.getByRole("button", { name: text.startAgent, exact: true }),
  });
  await project
    .getByRole("button", { name: text.startAgent, exact: true })
    .click();
  const form = project.getByRole("form");
  await form.getByRole("switch", { name: text.managed }).click();
  await waitForDefault(form);
  const start = form.getByRole("button", {
    name: text.startClaude,
    exact: true,
  });
  await pressAtEdge(start);
  await refused(page, start);
  expect(await launches(page)).toMatchObject([
    { op: "agent.start", args: { project_id: singleId, managed: true } },
  ]);
  await inView(project.getByRole("alert"), text.noPackage);
});

// Before ADE-515 these three refusals were drawn nowhere on the page.
for (const [launch, name] of [
  [held, "account"],
  ["package_unavailable", "package"],
] as const)
  test(`a past session refused for its ${name} says so on the project's agents`, async ({
    page,
  }, info) => {
    const past: Terminals_PastSession = {
      client: "claude_code",
      account_id: nightAccount,
      worktree_id: null,
      session_id: session,
      title: "Добавить поиск по заметкам",
      last_activity: ago(4),
      live: false,
      can_move_to_plan: false,
    };
    await addLateAnswers(page, "terminal.list");
    await open(page, `/?project=${teamId}&tab=agents`, {
      terminals: [],
      roles: [],
      launches: [launch],
    });
    const panel = page.getByRole("tabpanel", { name: "Агенты" });
    const form = panel.locator(".single-agent-start");
    await expect(form).toBeVisible();
    await answerWith(page, "terminal.list", {
      terminals: [],
      past_sessions: { plan_account_id: nightAccount, sessions: [past] },
    });
    await releaseAnswers(page);
    if (name === "package")
      await form.getByRole("switch", { name: text.managed }).click();
    // After a refusal the form reads its sessions again; the list is gone
    // meanwhile, and the answer must stand in view once it is back.
    await holdAnswers(page, "terminal.list");
    const go = form.getByRole("button", { name: text.past, exact: true });
    await pressAtEdge(go);
    await answerIsLate(page);
    await expect(form.getByText(past.title)).toHaveCount(0);
    await releaseAnswers(page);
    await expect(form.getByText(past.title)).toBeVisible();
    await refused(page, go);
    await inView(
      panel.getByRole("alert"),
      name === "account" ? text.held : text.noPackage,
    );
    // Under the form it was sent from, and not after the list of the agents.
    await rightUnder(go, panel.getByRole("alert"));
    await frame(page, info, `past-session-${name}`);
  });

test("the general list says that a stopped role's package was refused", async ({
  page,
}, info) => {
  const agent = worker.agent!;
  await open(page, "/?section=agents", {
    terminals: [
      {
        ...worker,
        state: "lost",
        agent: {
          ...agent,
          session: {
            ...agent.session,
            verification: "verified",
            resumable: true,
          },
          notes: ["managed_dialogue"],
        },
      },
    ],
    roles: endedRoles,
    launches: ["package_unavailable"],
  });
  const resume = page
    .locator(".global-roster-relaunch")
    .getByRole("button", { name: text.resume, exact: true });
  await resume.click();
  await refused(page, resume);
  await inView(page.getByRole("alert"), text.noPackage);
  await frame(page, info, "general-list-stopped-role");
});

const stopped: Common_Terminal = {
  ...worker,
  state: "exited",
  exit: {
    reason: "closed",
    status: { kind: "unix_code", code: 0 },
    forced: false,
    at: ago(3),
  },
  agent: { ...worker.agent!, state: "ended" },
};

// ADE-515, part 2: a case for each place, in one engine. The shared function is proven above in
// both, and only WebKit has failed it, so WebKit draws these.
const oneEngine = "one engine draws the place";

test("a stopped role's refused start stands under its button only", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", oneEngine);
  await open(
    page,
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    { terminals: [stopped], roles: endedRoles, launches: [held] },
  );
  const card = page.locator(".stopped-role");
  const start = card.getByRole("button", { name: text.start, exact: true });
  await expect(start).toBeEnabled();
  await start.click();
  await refused(page, start);
  const refusal = page.locator(".project-terminals").getByRole("alert");
  await inView(refusal, text.held);
  // The button is there to press again, and the refusal is next to it.
  await expect(start).toBeInViewport({ ratio: 1 });
  await rightUnder(card, refusal);
  await frame(page, info, "stopped-role");
  // The list of the agents has a role that waits, and keeps no copy.
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  await expect(panel.locator(".agent-row-waiting")).toHaveCount(1);
  await expect(panel.getByRole("alert")).toHaveCount(0);
});

test("a waiting role's refused removal is said in its row", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", oneEngine);
  await open(page, `/?project=${teamId}&tab=agents`, {});
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  const row = panel.locator(".agent-row-waiting");
  // The fixture's core removes no role.
  const remove = row.getByRole("button", {
    name: "Убрать роль «Лид»",
    exact: true,
  });
  await expect(remove).toBeEnabled();
  await remove.click();
  await inView(panel.getByRole("alert"), text.unsupported);
  // Playwright looks for `has` from inside the item, so it cannot begin at the panel.
  const item = panel.locator(".roster-item", {
    has: page.locator(".agent-row-waiting"),
  });
  await expect(item.getByRole("alert")).toHaveCount(1);
  await expect(remove).toBeEnabled();
  await frame(page, info, "removed-role");
});

test("of two stopped roles the pressed one says why it did not start", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", oneEngine);
  const agent = worker.agent!;
  const lost: Common_Terminal = {
    ...worker,
    state: "lost",
    agent: {
      ...agent,
      session: { ...agent.session, verification: "verified", resumable: true },
    },
  };
  const other = {
    id: "01a254bc-f780-7003-8003-5eed00000516",
    key: "dev-3",
    title: "Разработчик 3",
    terminal_id: "01a254bc-f780-7002-8002-5eed00000516",
  } satisfies Partial<Common_AdapterRole>;
  await open(page, "/?section=agents", {
    terminals: [
      lost,
      {
        ...lost,
        id: other.terminal_id,
        position: 2,
        title: other.title,
        agent: { ...lost.agent!, role_id: other.id },
      },
    ],
    roles: [...endedRoles, { ...endedRole, ...other }],
    launches: [held],
  });
  const row = (title: string) =>
    page.locator(".roster-item").filter({ hasText: title });
  const pressed = row("Разработчик 2");
  const start = pressed.locator(".global-roster-relaunch");
  const resume = start.getByRole("button", { name: text.resume, exact: true });
  await expect(resume).toBeEnabled();
  await expect(
    row(other.title).getByRole("button", { name: text.resume, exact: true }),
  ).toBeEnabled();
  await resume.click();
  await refused(page, resume);
  await inView(pressed.getByRole("alert"), text.held);
  await expect(
    pressed.locator(":scope > .global-roster-refusal").getByRole("alert"),
  ).toHaveCount(1);
  await expect(page.getByRole("alert")).toHaveCount(1);
  await frame(page, info, "two-stopped-roles");
});

test("a new session refused on the terminals leaves no copy with the agents", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "webkit", oneEngine);
  await open(page, `/?project=${teamId}&tab=agents`, {
    terminals: [],
    roles: [],
    launches: [held],
  });
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  const start = panel.locator('.single-agent-start button[type="submit"]');
  await expect(start).toBeEnabled();
  await expect(start).not.toHaveAttribute("aria-disabled", "true");
  await start.click();
  // The page leaves for the terminals, and the refusal is there.
  const refusal = page.locator(".project-terminals").getByRole("alert");
  await inView(refusal, text.held);
  expect(await launches(page)).toHaveLength(1);
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  await expect(start).toBeEnabled();
  await expect(panel.getByRole("alert")).toHaveCount(0);
});

test("a refusal of the terminals stands right under their tabs and header", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", oneEngine);
  await open(
    page,
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    {},
  );
  const terminal = page.locator(".project-terminals");
  // The fixture's core stops no agent.
  await terminal.locator(".role-tab-lead").getByRole("button").click();
  await terminal.locator(".core-confirm button.danger").click();
  await inView(terminal.getByRole("alert"), text.unsupported);
  await rightUnder(
    terminal.locator(".terminal-head"),
    terminal.getByRole("alert"),
  );
  await frame(page, info, "terminals");
});

// Several controls share one answer, and the pressed one has it.
test("a consent that was not revoked says so itself", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "webkit", oneEngine);
  await open(page, `/?project=${teamId}&tab=settings`, {
    consents,
    refuseConsent: true,
  });
  const group = page.getByRole("group", {
    name: "Платная работа после лимита",
  });
  const items = group.getByRole("listitem");
  await expect(items).toHaveCount(2);
  const revoke = items
    .first()
    .getByRole("button", { name: /^Запретить платную работу после лимита/ });
  await pressAtEdge(revoke);
  await inView(items.first().getByRole("alert"), text.internal);
  await expect(group.getByRole("alert")).toHaveCount(1);
  await expect(revoke).toBeEnabled();
});
