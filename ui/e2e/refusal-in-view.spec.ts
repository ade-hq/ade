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
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentRole,
  ago,
  ahead,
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
  answerWith,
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
  inTerminal: "Запустить в терминале",
  past: "Продолжить сессию",
  resume: "Продолжить",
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
  await expect(
    form.getByRole("button", { name: text.start, exact: true }),
  ).not.toBeInViewport();
  await name.press("Enter");
  const refusal = panel
    .getByRole("alert")
    .filter({ has: page.getByRole("button", { name: text.inTerminal }) });
  await expect(refusal).toBeInViewport({ ratio: 1 });
  // What the person typed and where they typed it stay.
  await expect(name).toBeFocused();
  await expect(name).toHaveValue(text.role);
  await frame(page, info, "package-role-form");
  // «Повторить» asks once more, and its answer comes into view too.
  await pressAtEdge(refusal.getByRole("button", { name: text.again }));
  await expect.poll(async () => (await launches(page)).length).toBe(2);
  await expect(refusal).toBeInViewport({ ratio: 1 });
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
  await pressAtEdge(
    form.getByRole("button", { name: text.adoptGo, exact: true }),
  );
  const refusal = page.getByRole("alert").filter({ hasText: text.held });
  await expect(refusal).toBeInViewport({ ratio: 1 });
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
  await pressAtEdge(
    form.getByRole("button", { name: text.startClaude, exact: true }),
  );
  await expect(
    project
      .getByRole("alert")
      .filter({ has: page.getByRole("button", { name: text.inTerminal }) }),
  ).toBeInViewport({ ratio: 1 });
  expect(await launches(page)).toMatchObject([
    { op: "agent.start", args: { project_id: singleId, managed: true } },
  ]);
});

// Before ADE-515 these three refusals were drawn nowhere on the page.
for (const [refused, name] of [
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
      launches: [refused],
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
    await pressAtEdge(
      form.getByRole("button", { name: text.past, exact: true }),
    );
    await expect.poll(async () => (await launches(page)).length).toBe(1);
    const refusal = panel.getByRole("alert");
    await expect(refusal).toHaveCount(1);
    await expect(refusal).toBeInViewport({ ratio: 1 });
    if (name === "account")
      await expect(refusal.locator("p").first()).toHaveText(text.held);
    else
      await expect(
        refusal.getByRole("button", { name: text.inTerminal }),
      ).toBeVisible();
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
  await page
    .locator(".global-roster-relaunch")
    .getByRole("button", { name: text.resume, exact: true })
    .click();
  await expect.poll(async () => (await launches(page)).length).toBe(1);
  await expect(
    page
      .getByRole("alert")
      .filter({ has: page.getByRole("button", { name: text.inTerminal }) }),
  ).toBeInViewport({ ratio: 1 });
  await frame(page, info, "general-list-stopped-role");
});
