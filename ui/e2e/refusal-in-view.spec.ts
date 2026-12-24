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
  Common_Terminal,
  Local_models_view,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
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
  await open(page, `/?project=${teamId}&tab=agents`, {
    launches: ["package_unavailable", "package_unavailable"],
  });
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  await panel.getByRole("button", { name: text.add, exact: true }).click();
  const form = panel.getByRole("form", { name: text.add });
  await form.getByRole("switch", { name: text.managed }).click();
  const name = form.getByRole("textbox", { name: text.name });
  await name.fill(text.role);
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
  await open(page, "/?section=agents", {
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

/** Presses the start on the card of the stopped role, which the core refuses. */
async function refuseOnCard(page: Page) {
  await open(
    page,
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    { terminals: [stopped], launches: [held] },
  );
  const card = page.locator(".stopped-role");
  const start = card.getByRole("button", { name: text.start, exact: true });
  await expect(start).toBeEnabled();
  await start.click();
  await refused(page, start);
  return { card, start };
}

test("a stopped role's refused start stands under its button", async ({
  page,
}, info) => {
  const { card, start } = await refuseOnCard(page);
  const refusal = page.locator(".project-terminals").getByRole("alert");
  await inView(refusal, text.held);
  // The button is there to press again, and the refusal is next to it.
  await expect(start).toBeInViewport({ ratio: 1 });
  const [above, below] = await Promise.all(
    [card, refusal].map(async (part) => (await part.boundingBox())!),
  );
  const gap = below!.y - (above!.y + above!.height);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThanOrEqual(16);
  await frame(page, info, "stopped-role");
});

test("the agents' list keeps no copy of a refusal from the terminals", async ({
  page,
}) => {
  await refuseOnCard(page);
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: "Агенты" });
  // A role that waits is in the list, and nothing was pressed for it.
  await expect(panel.locator(".agent-row-waiting")).toHaveCount(1);
  await expect(panel.getByRole("alert")).toHaveCount(0);
});

test("a waiting role's refused removal is said in its row", async ({
  page,
}, info) => {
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
  await expect(
    panel.locator(".roster-item", { has: row }).getByRole("alert"),
  ).toHaveCount(1);
  await expect(remove).toBeEnabled();
  await frame(page, info, "removed-role");
});

// The other forms by their kinds: where the answer stands to the button.

test("an answer after a whole list comes into view", async ({ page }) => {
  await open(page, `/?project=${teamId}&tab=settings`, {
    consents,
    refuseConsent: true,
  });
  const group = page.getByRole("group", { name: "Траты сверх плана" });
  const revoke = group.getByRole("button", { name: /^Отозвать согласие/ });
  await expect(revoke).toHaveCount(2);
  await pressAtEdge(revoke.first());
  await inView(group.getByRole("alert"), text.internal);
  await expect(revoke.first()).toBeEnabled();
});

test("an answer between the fields and their button comes into view", async ({
  page,
}) => {
  // What a phone's open keyboard leaves of the page.
  await page.setViewportSize({ width: 390, height: 500 });
  await open(page, `/?project=${teamId}&tab=worktree`, {});
  const panel = page.getByRole("tabpanel", { name: "Worktree" });
  await panel.getByRole("button", { name: "Новый worktree" }).click();
  const form = panel.locator("form.wt-create");
  const task = form.getByRole("textbox", { name: "Папка задачи" });
  await task.fill("fix-login");
  // Sent from the first field, with the rest of the form past the lower edge.
  await task.evaluate((element: HTMLElement) =>
    element.scrollIntoView({ block: "end", behavior: "instant" }),
  );
  await expect(
    form.getByRole("button", { name: "Создать", exact: true }),
  ).not.toBeInViewport();
  await task.press("Enter");
  await inView(form.getByRole("alert"), text.unsupported);
  await expect(task).toBeFocused();
  await expect(task).toHaveValue("fix-login");
});

test("an answer at the head of a long page comes into view", async ({
  page,
}) => {
  const view: Local_models_view = {
    runtime: "ollama",
    state: "connected",
    version: "0.40.22",
    models: Array.from({ length: 14 }, (_, index) => ({
      tag: `model-${String(index + 1)}:8b`,
      digest: String(index).padStart(64, "0"),
      bytes: 5_000_000_000,
    })),
    catalogue: [],
    job: null,
    problem: null,
    ram_available_bytes: 32 * 1024 ** 3,
    vram_available_bytes: null,
  };
  await addLateAnswers(page, "local_models.action");
  await open(page, "/?section=local-models", {});
  await answerIsLate(page);
  await answerWith(page, "local_models.action", view);
  await releaseAnswers(page);
  const row = page.locator(".local-models-list li").last();
  await expect(row).toContainText("model-14:8b");
  // From here on the fixture's core answers itself: it changes no model.
  await page.evaluate(() => {
    const late = Reflect.get(window, "ADE_LATE_ANSWERS") as {
      results: Record<string, object>;
    };
    delete late.results["local_models.action"];
  });
  await row.getByRole("button", { name: "Удалить", exact: true }).click();
  const confirm = row
    .locator("form")
    .getByRole("button", { name: "Удалить", exact: true });
  const refusal = page.getByRole("alert");
  await expect(refusal).toHaveCount(0);
  await confirm.click();
  await inView(refusal, text.unsupported);
  // The header stays over the page on a phone, and nothing is under it.
  const [header, answer] = await Promise.all(
    [page.locator(".app-header"), refusal].map(
      async (part) => (await part.boundingBox())!,
    ),
  );
  expect(answer!.y).toBeGreaterThanOrEqual(header!.y + header!.height);
});

test("a reading that nobody pressed for leaves the page where it is", async ({
  page,
}) => {
  // The fixture's core reads no models, so the first look at them fails.
  await addLateAnswers(page, "local_models.action");
  await open(page, "/?section=local-models", {});
  await answerIsLate(page);
  const down = await page.evaluate(() => {
    document.body.style.minBlockSize = "300vh";
    scrollTo({ top: innerHeight, behavior: "instant" });
    return scrollY;
  });
  expect(down).toBeGreaterThan(400);
  await releaseAnswers(page);
  const refusal = page.getByRole("alert");
  await expect(refusal).toHaveCount(1);
  await expect(refusal).not.toBeInViewport();
  expect(await page.evaluate(() => scrollY)).toBe(down);
});
